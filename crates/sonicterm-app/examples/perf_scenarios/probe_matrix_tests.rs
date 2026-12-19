use super::*;
use crate::probe::probe_tests::typing_probe;
use crate::record::{DispatchObservation, EchoSnapshot, UnattributedReason};
use crate::scenarios::MatrixCell;
use serde_json::json;
use std::time::{Duration, Instant};

/// The role launcher belongs only to live scratch. A downloaded shard cannot contain even a valid symlink.
#[cfg(unix)]
#[test]
fn pane_matrix_removes_its_local_player_after_the_session() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    std::fs::create_dir(root.join("workload")).unwrap();
    let link = root.join("workload/matrix-duplex");
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &link).unwrap();
    drop(GoFifos { scratch: root.to_owned(), roles: 1 });
    assert!(std::fs::symlink_metadata(link).is_err());
}

/// Launch only this libtest case through the production link. No hosted flags or role output are needed.
#[cfg(unix)]
#[test]
fn pane_matrix_duplex_launcher_binds_the_canonical_binary() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    const CHILD: &str = "SONICTERM_TEST_DUPLEX_BINDING";
    let install = |root: &Path| {
        let (probe, _) = typing_probe("S13", "default");
        let plan = MatrixCell::parse("1:all").unwrap().plan();
        std::fs::create_dir(root.join("workload")).unwrap();
        bootstrap::write_role_program(&plan, &probe.request, root, "nonce").unwrap();
        root.join("workload/matrix-duplex")
    };
    if let Ok(expected) = std::env::var(CHILD) {
        let program = PathBuf::from(std::env::args_os().next().unwrap());
        let exe = std::env::current_exe().unwrap();
        let bound = workload::duplex::bound_role();
        eprintln!("argv0={program:?} current_exe={exe:?} bound={bound} expected={expected}");
        assert_eq!(bound, expected == "valid");
        if bound {
            // A second installation from a linked executable must never retain the first scratch link.
            let next = tempfile::tempdir().unwrap();
            let target = std::fs::read_link(install(next.path())).unwrap();
            assert_eq!(target, exe.canonicalize().unwrap());
        }
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let link = install(scratch.path());
    let executable = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert_eq!(std::fs::read_link(&link).unwrap(), executable);
    let wrong = scratch.path().join("other/workload/matrix-duplex");
    std::fs::create_dir_all(wrong.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/bin/sh", &wrong).unwrap();
    let name = concat!(module_path!(), "::pane_matrix_duplex_launcher_binds_the_canonical_binary");
    let test = name.split_once("::").unwrap().1;
    for (argument, expected) in [
        (link.clone(), "valid"),
        (scratch.path().join("other/../workload/matrix-duplex"), "parent"),
        (wrong, "wrong-target"),
        (executable, "not-link"),
        (PathBuf::from("workload/matrix-duplex"), "relative"),
    ] {
        // Execute only the link we installed, varying argv[0] without ever executing an invalid target.
        let mut child = Command::new(&link)
            .arg0(&argument)
            .args([test, "--exact", "--nocapture"])
            .env(CHILD, expected)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "launcher case {expected}: {status}");
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("launcher case {expected} did not exit");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A live parser echo is a candidate, never proof the renderer presented that row.
#[test]
fn pane_matrix_rejects_stale_or_missing_presented_echo() {
    let (mut probe, pane) = typing_probe("S13", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    let start = Instant::now();
    probe.role_panes = vec![pane];
    probe.matrix = Some(Matrix::new(MatrixCell::parse("1:quiet").unwrap()));
    let trace = probe.matrix.as_mut().unwrap();
    trace.start(start, 100, Duration::from_secs(2));
    for (index, character) in ['a', 'b', 'c'].into_iter().enumerate() {
        let injected = start + Duration::from_millis(1 + index as u64 * 10);
        assert!(probe.type_next(
            &(),
            || injected,
            |probe, _, actual| {
                assert_eq!(actual, character);
                probe.app.__test_publish_pane_output(main, pane, actual.to_string().as_bytes());
            }
        ));
        probe.s13_turn_spent = false;
        let before = probe.echo_snapshot();
        let EchoSnapshot::Read { present: true, revision, .. } = before else {
            panic!("missing PTY candidate")
        };
        let observed = injected + Duration::from_millis(1);
        let started = observed + Duration::from_millis(1);
        let ended = started + Duration::from_millis(1);
        let seq = index as u64 + 3;
        let marker = match index {
            0 => None,
            1 => Some((seq, revision - 1)),
            _ => Some((seq, revision)),
        };
        probe.matrix.as_mut().unwrap().observe_echo(before, observed);
        probe.frames = seq;
        probe.matrix_attribute(
            &DispatchObservation { before, after: before, advanced: true },
            started,
            ended,
            marker,
        );
    }
    let trace = probe.matrix.as_ref().unwrap();
    let samples = serde_json::to_value(&trace.samples).unwrap();
    for index in 0..2 {
        assert_eq!(samples[index]["reason"], "revision-changed");
        assert_eq!(samples[index]["echo"], json!(null));
        assert_eq!(samples[index]["present"], json!(null));
    }
    let last = &samples[2];
    assert_eq!(last["index"], 2);
    assert_eq!(last["input"], "c");
    assert_eq!(last["route"], "window-input");
    assert_eq!(last["inject_ns"], 21_000_100);
    assert_eq!(last["echo"]["character"], "c");
    assert_eq!(last["echo"]["source"], "pty");
    assert_eq!(last["echo"]["time_ns"], 22_000_100);
    assert_eq!(last["present"]["start_ns"], 23_000_100);
    assert_eq!(last["present"]["time_ns"], 24_000_100);
    assert_eq!(last["present"]["seq"], 5);
    assert!(matches!(PROOF_SOURCE, "legacy-guarded" | "committed"));
    assert_eq!(last["present"]["source"], PROOF_SOURCE);
    assert_eq!(last["present"]["revision"], last["echo"]["revision"]);
    assert_eq!(last["present"]["pane"], pane);
    assert_eq!(probe.samples.iter().filter(|sample| sample.latency_ms.is_some()).count(), 1);
}

/// The two builds run the same PTY and window input. Only the source of proof may differ.
#[test]
fn pane_matrix_guarded_baseline_and_committed_head_have_workload_parity() {
    for (kind, frames_after, changed, expected) in [
        (Dispatch::Redraw, 5, false, true),
        (Dispatch::Native, 5, false, false),
        (Dispatch::Redraw, 6, false, false),
        (Dispatch::Redraw, 5, true, false),
    ] {
        let (mut probe, pane) = typing_probe("S13", "default");
        probe.role_panes = vec![pane];
        let main = sonicterm_app::app::synthetic_main_window_id();
        probe.main_id = Some(main);
        probe.matrix = Some(Matrix::new(MatrixCell::parse("1:quiet").unwrap()));
        probe.matrix.as_mut().unwrap().start(Instant::now(), 10, Duration::ZERO);
        probe.test_frames = Some(std::rc::Rc::new(std::cell::Cell::new(4)));
        let frames = probe.test_frames.clone().unwrap();
        assert!(probe.type_next(&(), Instant::now, |probe, _, character| {
            probe.app.__test_publish_pane_output(main, pane, character.to_string().as_bytes());
        }));
        let invocation =
            Invocation::of(InvocationKind::WindowEvent { redraw: true }, Some(main), false);
        probe.forward(&(), kind, invocation, |app, _| {
            if changed {
                // Moving the target into history changes its displayed slot even if the row text survives.
                app.__test_publish_pane_output(main, pane, &b"\r\n".repeat(24));
            }
            frames.set(frames_after);
        });
        probe.close_sample(UnattributedReason::NoCandidate);
        let trace = probe.matrix.as_ref().unwrap().document();
        assert_eq!(trace["samples"][0]["input"], "a");
        assert_eq!(trace["samples"][0]["route"], "window-input");
        assert_eq!(trace["samples"][0]["pane"], pane);
        assert_eq!(trace["credited"], usize::from(expected && PROOF_SOURCE == "legacy-guarded"));
        assert_eq!(trace["proof_source"], PROOF_SOURCE);
    }
}

/// A blocked read, an echo first seen during the frame and a row changed after admission stay omissions.
#[test]
fn pane_matrix_preserves_the_guarded_oracles_omissions() {
    for (cause, expected) in [(0, "lock-busy"), (1, "echo-during-frame"), (2, "revision-changed")] {
        let (mut probe, pane) = typing_probe("S2", "default");
        let main = sonicterm_app::app::synthetic_main_window_id();
        let start = Instant::now();
        probe.role_panes = vec![pane];
        probe.main_id = Some(main);
        probe.matrix = Some(Matrix::new(MatrixCell::parse("1:control-S2").unwrap()));
        probe.matrix.as_mut().unwrap().start(start, 10, Duration::ZERO);
        probe.test_frames = Some(std::rc::Rc::new(std::cell::Cell::new(4)));
        let frames = probe.test_frames.clone().unwrap();
        probe.open_typing_sample(Instant::now).unwrap();
        if cause != 1 {
            probe.app.__test_publish_pane_output(main, pane, b"a");
        }
        let parser = Arc::clone(&probe.role_pane(0).unwrap().parser);
        let guard = (cause == 0).then(|| parser.lock());
        let invocation =
            Invocation::of(InvocationKind::WindowEvent { redraw: true }, Some(main), false);
        probe.forward(&(), Dispatch::Redraw, invocation, |app, _| {
            if cause != 0 {
                app.__test_publish_pane_output(main, pane, if cause == 1 { b"a" } else { b"b" });
            }
            frames.set(5);
        });
        drop(guard);
        assert_eq!(probe.matrix.unwrap().samples[0].reason, expected);
    }
}

/// Without an owned visible foreground pane neither proof source can credit a parser snapshot.
#[test]
fn pane_matrix_forward_omits_a_parser_only_candidate() {
    use crate::probe::{Dispatch, Invocation, InvocationKind};
    let (mut probe, pane) = typing_probe("S2", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    let start = Instant::now();
    probe.matrix = Some(Matrix::new(MatrixCell::parse("1:control-S2").unwrap()));
    probe.matrix.as_mut().unwrap().start(start, 10, Duration::ZERO);
    probe.test_frames = Some(std::rc::Rc::new(std::cell::Cell::new(4)));
    let frames = probe.test_frames.clone().unwrap();
    probe.open_typing_sample(Instant::now).unwrap();
    probe.app.__test_publish_pane_output(main, pane, b"a");
    let invocation = Invocation::of(InvocationKind::WindowEvent { redraw: true }, None, false);
    probe.forward(&(), Dispatch::Redraw, invocation, |_, _| frames.set(5));
    assert_eq!(probe.samples[0].latency_ms, None);
    probe.open_typing_sample(Instant::now).unwrap();
    probe.close_sample(UnattributedReason::NoCandidate);
    let document = probe.matrix.as_ref().unwrap().document();
    assert_eq!(document["samples"][0]["reason"], "revision-changed");
    assert_eq!(document["samples"][1]["reason"], "no-candidate");
    assert_eq!(document["samples"][1]["present"], json!(null));
}

/// The S3 control has no latency fields and needs all the full fixture bytes, not the short fixture.
#[test]
fn pane_matrix_full_flood_proves_progress_and_cannot_borrow_short_delivery() {
    let mut trace = Matrix::new(MatrixCell::parse("1:control-S3").unwrap());
    trace.start(Instant::now(), 10, Duration::ZERO);
    trace.roles.push(Role::new(0, 22, (120, 25), true));
    trace.roles[0].observe(50, 5_642_880).unwrap();
    trace.roles[0].finish(10, 90, true).unwrap();
    trace.stop(90, Duration::from_secs(1), 4096).unwrap();
    assert!(trace.problem().is_some());
    trace.roles[0].observe(80, 56_428_800).unwrap();
    trace.roles[0].finish(10, 90, true).unwrap();
    assert_eq!(trace.problem(), None);
    let receipt = trace.document();
    assert_eq!(receipt["cell"], "1:control-S3");
    assert_eq!(receipt["foreground"], 0);
    assert_eq!(receipt["samples"], json!([]));
    assert_eq!(receipt["go_ns"], 10);
    assert_eq!(receipt["end_ns"], 90);
    for key in ["credited", "omitted", "p95_ns", "p99_ns"] {
        assert!(receipt.get(key).is_none());
    }
}

/// Interpret only complete parsed workload rows; the READY line, empty cells and an in-flight line add no bytes.
#[test]
fn pane_matrix_progress_uses_lifetime_rows_and_the_actual_flood_width() {
    use sonicterm_grid::grid::Grid;
    use sonicterm_vt::vt::{CaptureStagingPool, Parser};
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(80, 5), None, CaptureStagingPool::new());
    parser.grid_mut().set_scrollback_limit(2);
    parser.advance(b"READY 0\r\n");
    let origin = lifetime_row(parser.grid()).unwrap();
    parser.advance(&b"y\r\n".repeat(20));
    parser.advance(b"y");
    assert_eq!(lifetime_row(parser.grid()).unwrap() - origin, 20);
    assert_eq!(flood_bytes(20, 80), Some(40));
    assert_eq!(flood_bytes(2_000_001, 80), Some(4_000_000));
    assert_eq!(flood_bytes(2_000_002, 80), Some(4_000_128));
    assert_eq!(flood_bytes(2_409_600, 127), Some(56_428_800));
    assert_eq!(flood_bytes(2_819_200, 80), Some(56_428_800));
    assert_eq!(flood_bytes(2_819_200, 0), None);
}

/// No valid sample may outlive a mismatched input, missing role, partial clock or unsettled teardown.
#[test]
fn pane_matrix_invalidates_incomplete_runs_and_retains_failure_evidence() {
    use crate::record::Status;
    let (mut probe, _) = typing_probe("S13", "default");
    probe.matrix = Some(Matrix::new(MatrixCell::parse("1:quiet").unwrap()));
    probe.outcome = Some((Status::Valid, None));
    let result = probe.result(true);
    assert_eq!(result.status, Status::Invalid);
    assert!(result.invalid_reason.unwrap().contains("matrix"));
    probe.outcome = Some((Status::Timeout, Some("deadline".into())));
    let result = probe.result(false);
    assert_eq!(result.status, Status::Timeout);
    assert_eq!(result.invalid_reason.as_deref(), Some("deadline"));
    let mut document = result.to_json();
    probe.append_matrix(&mut document);
    assert_eq!(document["cell"], "1:quiet");
    assert_eq!(document["samples"], json!([]));
    assert_eq!(document["go_ns"], json!(null));
    assert_eq!(document["proof_source"], PROOF_SOURCE);
    assert!(document.get("pane_matrix").is_none());
}

/// PTY progress is measured from the pre-release cursor and cannot continue after the workload closes.
#[test]
fn pane_matrix_sampling_stops_at_the_workload_boundary_and_checks_live_pty() {
    let (mut probe, pane) = typing_probe("S3", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    probe.role_panes = vec![pane];
    let cell = MatrixCell::parse("1:control-S3").unwrap();
    probe.plan = Arc::new(cell.plan());
    probe.matrix = Some(Matrix::new(cell));
    probe.matrix_prepare().unwrap();
    let start = Instant::now();
    probe.matrix.as_mut().unwrap().start(start, 100, Duration::ZERO);
    probe.app.__test_publish_pane_output(main, pane, b"y\r\ny\r\n");
    probe.matrix_observe(Instant::now(), false).unwrap();
    let trace = probe.matrix.as_ref().unwrap();
    assert_eq!(trace.roles[0].load_bytes, 4);
    assert_eq!(trace.roles[0].progress_ns.len(), 1);
    assert_eq!(probe.matrix_finish().unwrap_err(), "missing live pane for role 0");
}

// Example tests build without test-support. Borrow the seeded pane through the public iterator
// without changing its registry membership or replacing its parser.
fn seeded_pane_mut(probe: &mut Probe, pane: u64) -> &mut PaneState {
    probe
        .app
        .main_panes_mut()
        .unwrap()
        .into_iter()
        .find_map(|(&candidate, state)| (candidate == pane).then_some(state))
        .expect("seeded main pane")
}

/// An attached PTY is not enough: the same private child must pass while live and fail after exit.
/// No native window, login shell, user startup files or shared session participates in the check.
#[test]
fn pane_matrix_finish_distinguishes_live_and_exited_private_pty() {
    use sonicterm_io::pty::{PtyHandle, ShellSpawnOpts};
    let scratch = tempfile::tempdir().unwrap();
    let opts = ShellSpawnOpts {
        clean_e2e: true,
        cwd: Some(scratch.path().to_owned()),
        ..Default::default()
    };
    #[cfg(unix)]
    let (command, args) = ("/bin/sh", vec!["-c".into(), "IFS= read -r line; exit 0".into()]);
    #[cfg(windows)]
    let (command, args) =
        ("cmd.exe", vec!["/D".into(), "/Q".into(), "/C".into(), "set /p line=".into()]);
    let pty = PtyHandle::spawn_with_args_and_opts(command, &args, 80, 24, opts).unwrap();
    #[cfg(windows)]
    pty.send_input_nonblocking(b"\x1b[1;1R".to_vec()).expect("answer ConPTY cursor query");
    let observed = pty.exit_observed();
    let child = pty.child_exit_probe();
    let (mut probe, pane) = typing_probe("S13", "default");
    assert!(seeded_pane_mut(&mut probe, pane).pty.replace(pty).is_none());
    probe.role_panes = vec![pane];
    let cell = MatrixCell::parse("1:quiet").unwrap();
    probe.plan = Arc::new(cell.plan());
    for exited in [false, true] {
        probe.matrix = Some(Matrix::new(cell));
        probe.matrix_prepare().unwrap();
        probe.matrix.as_mut().unwrap().start(Instant::now(), 10, Duration::ZERO);
        if exited {
            // The child reads one line and exits without running its contents. Observe its exit
            // before finalization so neither a scheduled write nor a kill request stands in for it.
            let pty = probe.role_pane(0).unwrap().pty.as_ref().unwrap();
            pty.send_input_nonblocking(b"done\r".to_vec()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !child.has_exited().unwrap() {
                assert!(Instant::now() < deadline, "private PTY did not exit");
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            assert!(!child.has_exited().unwrap());
        }
        assert_eq!(observed.is_exited(), exited);
        let result = probe.matrix_finish();
        if exited {
            assert_eq!(result.unwrap_err(), "missing live pane for role 0");
        } else {
            result.unwrap();
        }
        assert_eq!(probe.matrix.as_ref().unwrap().roles[0].alive, !exited);
    }
    assert!(probe.app.finish_session());
}

/// A closed sample stays tied to its own injection. Repeated symbols and reused frame counters cannot lend a credit.
#[test]
fn pane_matrix_reconciles_all_credits_and_rejects_duplicate_sequences() {
    let (mut probe, pane) = typing_probe("S2", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    let cell = MatrixCell::parse("1:control-S2").unwrap();
    let start = Instant::now();
    let mut trace = Matrix::new(cell);
    trace.start(start, 10, Duration::ZERO);
    let mut role = Role::new(0, pane, (80, 24), false);
    role.finish(10, 1_000_000_010, true).unwrap();
    trace.roles.push(role);
    probe.matrix = Some(trace);
    let DriverState::Typing(typing) = &mut probe.driver else { unreachable!() };
    typing.chars = 200;
    for index in 0..200 {
        let injected = start + Duration::from_millis(4 * index + 1);
        let character = probe.open_typing_sample(|| injected).unwrap();
        probe.app.__test_publish_pane_output(main, pane, character.to_string().as_bytes());
        let before = probe.echo_snapshot();
        let EchoSnapshot::Read { present: true, revision, .. } = before else {
            panic!("no candidate")
        };
        let observed = injected + Duration::from_millis(1);
        probe.matrix.as_mut().unwrap().observe_echo(before, observed);
        probe.frames = index + 1;
        probe.matrix_attribute(
            &DispatchObservation { before, after: before, advanced: true },
            injected + Duration::from_millis(2),
            injected + Duration::from_millis(3),
            Some((index + 1, revision)),
        );
    }
    let trace = probe.matrix.as_mut().unwrap();
    trace.stop(1_000_000_010, Duration::from_millis(1), 1000).unwrap();
    assert_eq!(trace.problem(), None);
    let report = trace.document();
    assert_eq!(report["credited"], 200);
    assert_eq!(report["omitted"], 0);
    assert_eq!(report["p95_ns"], 3_000_000);
    assert_eq!(report["p99_ns"], 3_000_000);
    trace.samples[199].present.as_mut().unwrap().seq = 1;
    assert!(trace.problem().is_some());
}

/// Drive the native sampling path with deterministic timestamps; the final 480 inputs have independent
/// echo observations and frame sequences. The first 120 retain their injection but have no candidate.
#[test]
fn pane_matrix_full_population_needs_480_fresh_credits_and_settled_teardown() {
    let (mut probe, pane) = typing_probe("S13", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    let cell = MatrixCell::parse("1:quiet").unwrap();
    let start = Instant::now();
    probe.plan = Arc::new(cell.plan());
    probe.role_panes = vec![pane];
    probe.matrix = Some(Matrix::new(cell));
    probe.matrix_prepare().unwrap();
    probe.matrix.as_mut().unwrap().start(start, 10, Duration::ZERO);
    let DriverState::Typing(typing) = &mut probe.driver else { unreachable!() };
    typing.chars = 600;
    for index in 0..600 {
        let injected = start + Duration::from_millis(4 * index + 1);
        let input = probe.open_typing_sample(|| injected).unwrap();
        probe.app.__test_publish_pane_output(main, pane, input.to_string().as_bytes());
        if index < 120 {
            probe.close_sample(UnattributedReason::NoCandidate);
            continue;
        }
        let before = probe.echo_snapshot();
        let EchoSnapshot::Read { present: true, revision, .. } = before else {
            panic!("no echo for {index}")
        };
        probe.matrix.as_mut().unwrap().observe_echo(before, injected + Duration::from_millis(1));
        probe.frames = index + 1;
        probe.matrix_attribute(
            &DispatchObservation { before, after: probe.echo_snapshot(), advanced: true },
            injected + Duration::from_millis(2),
            injected + Duration::from_millis(3),
            Some((index + 1, revision)),
        );
    }
    let end_ns = 2_400_000_010;
    let trace = probe.matrix.as_mut().unwrap();
    trace.roles[0].finish(10, end_ns, true).unwrap();
    trace.stop(end_ns, Duration::from_secs(1), 4096).unwrap();
    assert_eq!(trace.problem(), None);
    assert_eq!(trace.document()["credited"], 480);
    assert_eq!(trace.document()["omitted"], 120);
    let mut last = trace.samples.pop().unwrap();
    assert!(trace.problem().is_some(), "599 samples are not a complete trial");
    let present = last.present.take().unwrap();
    let echo = last.echo.take().unwrap();
    last.reason = "no-candidate";
    trace.samples.push(last);
    assert!(trace.problem().unwrap().contains("479 credits"));
    let prior_revision = trace.samples[598].present.as_ref().unwrap().revision;
    let last = &mut trace.samples[599];
    last.present = Some(present);
    last.echo = Some(echo);
    last.reason = "credited";
    let revision = last.present.as_ref().unwrap().revision;
    last.present.as_mut().unwrap().revision = prior_revision;
    last.echo.as_mut().unwrap().revision = prior_revision;
    assert!(trace.problem().unwrap().contains("fresh presentation"));
    let last = &mut trace.samples[599];
    last.present.as_mut().unwrap().revision = revision;
    last.echo.as_mut().unwrap().revision = revision;
    last.present.as_mut().unwrap().time_ns = end_ns + 1;
    assert!(trace.problem().unwrap().contains("fresh presentation"));
    trace.samples[599].present.as_mut().unwrap().time_ns = end_ns;
    assert_eq!(trace.problem(), None);
    probe.outcome = Some((Status::Valid, None));
    assert_eq!(probe.result(true).status, Status::Valid);
    probe.outcome = Some((Status::Valid, None));
    let incomplete = probe.result(false);
    assert_eq!(incomplete.status, Status::Invalid);
    assert_eq!(incomplete.invalid_reason.as_deref(), Some("unsettled matrix session"));
}

/// The input must create a new target. An already-matching cell is not a PTY echo of this injection.
#[test]
fn pane_matrix_never_credits_a_preexisting_echo() {
    let (mut probe, pane) = typing_probe("S2", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    probe.role_panes = vec![pane];
    probe.main_id = Some(main);
    probe.matrix = Some(Matrix::new(MatrixCell::parse("1:control-S2").unwrap()));
    probe.matrix.as_mut().unwrap().start(Instant::now(), 10, Duration::ZERO);
    probe.test_frames = Some(std::rc::Rc::new(std::cell::Cell::new(4)));
    let frames = probe.test_frames.clone().unwrap();
    probe.app.__test_publish_pane_output(main, pane, b"a");
    probe.open_typing_sample(Instant::now).unwrap();
    let invocation =
        Invocation::of(InvocationKind::WindowEvent { redraw: true }, Some(main), false);
    probe.forward(&(), Dispatch::Redraw, invocation, |_, _| frames.set(5));
    probe.close_sample(UnattributedReason::NoCandidate);
    assert_eq!(probe.samples[0].latency_ms, None);
    assert_eq!(probe.matrix.unwrap().samples[0].reason, "revision-changed");
}

/// The duplex role needs two marker rows above a real scroll region, with room for the complete block counter.
#[test]
fn pane_matrix_duplex_probe_checks_geometry_prompt_index_and_parsed_load() {
    let (mut probe, pane) = typing_probe("S13", "default");
    let main = sonicterm_app::app::synthetic_main_window_id();
    let cell = MatrixCell::parse("1:all").unwrap();
    probe.plan = Arc::new(cell.plan());
    probe.matrix = Some(Matrix::new(cell));
    probe.role_panes = vec![pane];
    probe.main_id = Some(main);
    for (cols, rows) in [(11, 4), (12, 3), (11, 3)] {
        probe.role_pane(0).unwrap().parser.lock().resize(cols, rows);
        assert_eq!(probe.matrix_prepare().unwrap_err(), "matrix grid too small for duplex bands");
    }
    probe.role_pane(0).unwrap().parser.lock().resize(12, 4);
    probe.matrix_prepare().unwrap();
    let start = Instant::now();
    probe.matrix.as_mut().unwrap().start(start, 10, Duration::ZERO);
    let DriverState::Typing(typing) = &mut probe.driver else { unreachable!() };
    typing.origin = None;
    typing.chars = 600;
    probe.run_scan(start);
    assert!(probe.open_typing_sample(Instant::now).is_none());
    probe.app.__test_publish_pane_output(main, pane, workload::duplex::START);
    probe.run_scan(start);
    let DriverState::Typing(typing) = &probe.driver else { unreachable!() };
    let origin = typing.origin.unwrap();
    assert_eq!(origin.1, 4);
    assert_eq!(typing.cols, 12);
    for index in 0..=36 {
        let character = probe.open_typing_sample(Instant::now).unwrap();
        assert_eq!(character, crate::record::typed_character(index));
        let target = probe.open_sample.as_ref().unwrap().target;
        assert_eq!((target.abs_row, target.col), origin);
        if index == 0 {
            probe.app.__test_publish_pane_output(main, pane, b"\x1b[H\x1b[2K000:a!\x1b[999;1H");
        }
        if index < 36 {
            probe.close_sample(UnattributedReason::NoCandidate);
        }
    }
    // Position and symbol both repeat, but an earlier injection's index cannot satisfy this one.
    assert!(matches!(probe.echo_snapshot(), EchoSnapshot::Read { present: false, .. }));
    probe.app.__test_publish_pane_output(main, pane, b"\x1b[H\x1b[2K036:a!\x1b[999;1H");
    assert!(matches!(probe.echo_snapshot(), EchoSnapshot::Read { present: true, .. }));
    probe.app.__test_publish_pane_output(main, pane, &b"y\r\n".repeat(256));
    probe.app.__test_publish_pane_output(main, pane, b"\x1b[2;1H\x1b[2K0000000001");
    probe.matrix_observe(Instant::now(), true).unwrap();
    assert_eq!(probe.matrix.as_ref().unwrap().roles[0].load_bytes, 0);
    probe.app.__test_publish_pane_output(main, pane, b"!\x1b[999;1H");
    probe.matrix_observe(Instant::now(), true).unwrap();
    let role = &probe.matrix.as_ref().unwrap().roles[0];
    assert_eq!(role.load_bytes, workload::duplex::BLOCK_BYTES);
    assert_eq!(role.progress_ns.len(), 1);
    assert!(matches!(probe.echo_snapshot(), EchoSnapshot::Read { present: true, .. }));
}

/// A measured writer cannot be inferred from a silent replacement. All planned panes must stay in the visible split.
#[test]
fn pane_matrix_refuses_duplicate_or_hidden_role_geometry() {
    let (mut probe, pane) = typing_probe("S13", "default");
    let cell = MatrixCell::parse("2:one").unwrap();
    probe.plan = Arc::new(cell.plan());
    probe.matrix = Some(Matrix::new(cell));
    probe.role_panes = vec![pane, pane];
    assert!(probe.matrix_prepare().is_err());
    let other = probe.app.__test_seed_counting_tab("other");
    probe.role_panes = vec![pane, other];
    assert!(probe.matrix_prepare().is_err());
}

/// Even matching text in a stable row is not evidence unless both reads resolve the same visible
/// foreground slot. A headless frame has no committed marker, even in the positive ownership case.
#[test]
fn pane_matrix_checks_the_window_owner_on_both_sides_of_presentation() {
    for case in ["visible", "before", "after", "inactive", "zoomed", "pinned", "column"] {
        let (mut probe, pane) = typing_probe("S2", "default");
        let main = sonicterm_app::app::synthetic_main_window_id();
        probe.main_id = Some(main);
        probe.role_panes = vec![pane];
        probe.matrix = Some(Matrix::new(MatrixCell::parse("1:control-S2").unwrap()));
        probe.matrix.as_mut().unwrap().start(Instant::now(), 10, Duration::ZERO);
        probe.test_frames = Some(std::rc::Rc::new(std::cell::Cell::new(4)));
        let frames = probe.test_frames.clone().unwrap();
        probe.open_typing_sample(Instant::now).unwrap();
        probe.app.__test_publish_pane_output(main, pane, b"a");
        let owner = Arc::clone(&probe.role_pane(0).unwrap().redraw_target);
        assert!(probe.echo_read().1.is_some(), "{case}: initially visible");
        match case {
            "before" => *owner.lock() = Some(WindowId::from(81)),
            "inactive" => probe.app.main_tab_states_mut().unwrap()[0].active_pane = pane + 1,
            "zoomed" => assert!(probe.app.main_tab_states_mut().unwrap()[0].tree.toggle_zoom(pane)),
            "pinned" => {
                seeded_pane_mut(&mut probe, pane).pin_viewport_top(Some(0));
                assert_eq!(probe.role_pane(0).unwrap().viewport_top_abs, Some(0));
            }
            "column" => probe.open_sample.as_mut().unwrap().target.col = 80,
            _ => {}
        }
        assert_eq!(probe.echo_read().1.is_some(), matches!(case, "visible" | "after"), "{case}");
        let invocation =
            Invocation::of(InvocationKind::WindowEvent { redraw: true }, Some(main), false);
        probe.forward(&(), Dispatch::Redraw, invocation, |_, _| {
            *owner.lock() = if case == "after" { Some(WindowId::from(81)) } else { Some(main) };
            frames.set(5);
        });
        probe.close_sample(UnattributedReason::NoCandidate);
        let sample = &probe.matrix.as_ref().unwrap().samples[0];
        let expected = match case {
            "visible" if PROOF_SOURCE == "legacy-guarded" => "credited",
            "column" => "no-candidate",
            _ => "revision-changed",
        };
        assert_eq!(sample.reason, expected, "{case}");
        assert_eq!(sample.present.is_some(), expected == "credited", "{case}");
        assert_eq!(probe.samples[0].latency_ms.is_some(), expected == "credited", "{case}");
    }
}

/// A writer's first and final unwatched stretches count too; identical reads are not advances.
#[test]
fn pane_matrix_role_progress_tracks_absent_stalled_and_regressing_writers() {
    let mut role = Role::new(0, 43, (30, 5), true);
    role.observe(150, 20).unwrap();
    role.observe(180, 20).unwrap();
    role.observe(190, 24).unwrap();
    assert!(role.observe(200, 22).is_err());
    assert!(role.observe(190, 26).is_err());
    assert!(role.finish(100, 300, false).is_err());
    role.finish(100, 300, true).unwrap();
    assert_eq!(
        serde_json::to_value(&role).unwrap(),
        json!({"role":0,"pane":43,"cols":30,"rows":5,
        "alive":true,"loaded":true,"load_bytes":24,"max_gap_ns":110,"progress_ns":[150,190]})
    );
    assert!(role.finish(100, 1_000_000_191, true).is_err());
    let mut empty = Role::new(1, 42, (30, 5), true);
    assert!(empty.finish(100, 200, true).is_err());
    let mut quiet = Role::new(1, 42, (30, 5), false);
    quiet.finish(100, 200, true).unwrap();
    assert_eq!(serde_json::to_value(quiet).unwrap()["max_gap_ns"], json!(null));
}

/// Each scheduled slot launches a fresh process. Its GO must share an epoch with prior slots,
/// while the in-trial clock advances by the exact monotonic duration rather than coarse OS ticks.
#[test]
fn efficiency_matrix_go_has_a_cross_process_epoch() {
    let (mut probe, _) = typing_probe("S13", "default");
    probe.matrix = Some(Matrix::new(MatrixCell::parse("1:quiet").unwrap()));
    probe.matrix_start().unwrap();
    let trace = probe.matrix.as_ref().unwrap();
    let (origin, stamp, _) = trace.origin.unwrap();
    assert!(stamp > 0);
    assert_eq!(trace.stamp(origin + Duration::from_nanos(37)), Some(stamp + 37));
}

/// Exercise the real GO/finish calls without a PTY. An empty role list isolates the clock;
/// the CPU baseline is zero so even a short test turn has a positive process CPU delta.
fn clock_trial() -> Probe {
    let (mut probe, _) = typing_probe("S13", "default");
    probe.matrix = Some(Matrix::new(MatrixCell::parse("1:quiet").unwrap()));
    // Windows may report zero until the first accounting tick in a fresh test process.
    let deadline = Instant::now() + Duration::from_secs(2);
    while sample_cpu_time().unwrap().is_zero() {
        assert!(Instant::now() < deadline, "process CPU clock never advanced");
        std::hint::spin_loop();
    }
    probe.matrix_start().unwrap();
    probe.matrix.as_mut().unwrap().origin.as_mut().unwrap().2 = Duration::ZERO;
    probe
}

fn trial_go(probe: &Probe) -> u64 {
    probe.matrix.as_ref().unwrap().origin.unwrap().1
}

fn trial_end(probe: &mut Probe) -> u64 {
    probe.matrix_finish().unwrap();
    probe.matrix.as_ref().unwrap().end_ns.unwrap()
}

/// Simulate a delayed pairing after the GO clock read. No event uses the paired Instant here;
/// the end must come from a new absolute sample, not the interpolated event clock.
#[test]
fn efficiency_matrix_finish_is_independent_of_event_clock_pairing() {
    let mut probe = clock_trial();
    probe.matrix.as_mut().unwrap().origin.as_mut().unwrap().0 += Duration::from_secs(3600);
    let earliest = monotonic_ns().unwrap();
    let end = trial_end(&mut probe);
    assert!((earliest..=monotonic_ns().unwrap()).contains(&end));
}

/// Consecutive launches share one timeline without a sleep or spacer tick between trials.
#[test]
fn efficiency_matrix_consecutive_trials_read_both_boundaries_directly() {
    let mut first = clock_trial();
    let first_go = trial_go(&first);
    let earliest_end = monotonic_ns().unwrap();
    let first_end = trial_end(&mut first);
    let latest_end = monotonic_ns().unwrap();
    let mut second = clock_trial();
    let second_go = trial_go(&second);
    assert!(first_go < first_end && first_end <= second_go);
    assert!((earliest_end..=latest_end).contains(&first_end));
    assert!(second_go < trial_end(&mut second));
}

/// The second launch really starts before the first ends. No coarse tick or rounding may
/// turn these overlapping intervals into adjacent intervals accepted by the replay reader.
#[test]
fn efficiency_matrix_nested_trials_preserve_real_overlap() {
    let mut first = clock_trial();
    let mut second = clock_trial();
    let second_go = trial_go(&second);
    let second_end = trial_end(&mut second);
    let first_end = trial_end(&mut first);
    assert!(trial_go(&first) <= second_go && second_go < second_end && second_end <= first_end);
    assert!(first_end > second_go);
}

/// Scale the whole counter exactly, including sub-millisecond ticks and products wider than u64.
#[test]
fn efficiency_matrix_qpc_scaling_is_checked_before_narrowing() {
    assert_eq!(qpc_ns(10_000_000_000_001, 10_000_000), Some(1_000_000_000_000_100));
    assert_eq!(qpc_ns(2, 3), Some(666_666_666));
    for (ticks, frequency) in [(-1, 1), (1, -1), (1, 0), (i64::MAX, 1)] {
        assert_eq!(qpc_ns(ticks, frequency), None);
    }
}

/// Darwin's sleep-inclusive monotonic clock is not the uptime clock used by Instant and Python.
#[cfg(target_os = "macos")]
#[test]
fn efficiency_matrix_darwin_go_and_end_are_inside_raw_uptime_brackets() {
    fn raw_ns() -> u64 {
        let mut stamp = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        let result =
            // SAFETY: clock_gettime receives a live, writable timespec for the entire call.
            unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut stamp) };
        assert_eq!(result, 0);
        stamp.tv_sec as u64 * 1_000_000_000 + stamp.tv_nsec as u64
    }
    let before = raw_ns();
    let mut probe = clock_trial();
    assert!((before..=raw_ns()).contains(&trial_go(&probe)));
    let before = raw_ns();
    let end = trial_end(&mut probe);
    assert!((before..=raw_ns()).contains(&end));
}

/// A quiet trial and its stream counterpart must select the same foreground role and layout.
/// Different tails exercise both nearest ranks after excluding missing credits.
#[test]
fn efficiency_isolation_uses_the_matched_foreground_tails() {
    for count in [2, 4, 8, 16, 32] {
        let quiet = MatrixCell::parse(&format!("{count}:quiet")).unwrap();
        let loaded = MatrixCell::parse(&format!("{count}:one")).unwrap();
        assert_eq!(quiet.foreground(), loaded.foreground());
        assert_eq!(quiet.plan().roles.len(), count);
        assert_eq!(loaded.plan().roles.len(), count);
        assert_eq!(loaded.plan().roles[loaded.foreground()], Workload::IdleShell);
        assert_eq!(loaded.plan().roles[0], Workload::SustainedFlood);
        assert_eq!(quiet.plan().roles, vec![Workload::IdleShell; count]);
    }
    let mut quiet = (1..=100).collect::<Vec<u64>>();
    let mut loaded = quiet.clone();
    loaded[94..].copy_from_slice(&[190, 191, 192, 193, 297, 298]);
    assert_eq!(percentiles(&mut quiet), Some((95, 99)));
    assert_eq!(percentiles(&mut loaded), Some((190, 297)));
    assert_eq!(percentiles(&mut []), None);
}

/// The throughput denominator counts completed two-byte lines and 128-byte payload lines,
/// never the prompt, a partial wrapped line or a configured but undelivered flood.
#[test]
fn efficiency_flood_counts_only_verified_output_and_positive_process_cpu() {
    use crate::probe::efficiency::{cpu_delta_ns, delivered_bytes};
    let workload = Workload::Flood { lines: 10, bulk_bytes: 256 };
    assert_eq!(delivered_bytes(workload, 14, 80), Some(276));
    assert_eq!(delivered_bytes(workload, 12, 127), Some(276));
    for rows in [0, 10, 12, 13, 15] {
        assert_eq!(delivered_bytes(workload, rows, 80), None);
    }
    assert_eq!(delivered_bytes(Workload::SustainedFlood, 500_000, 80), Some(1_000_000));
    assert_eq!(delivered_bytes(Workload::SustainedFlood, u64::MAX, 80), None);
    assert_eq!(delivered_bytes(Workload::IdleShell, 500_000, 80), None);
    let start = Duration::from_millis(250);
    assert_eq!(cpu_delta_ns(Some(start), Some(Duration::from_secs(2))), Some(1_750_000_000));
    for end in [None, Some(start), Some(Duration::ZERO)] {
        assert_eq!(cpu_delta_ns(Some(start), end), None);
    }
    assert_eq!(cpu_delta_ns(None, Some(start)), None);
}

/// Physical samples belong to one process and one ordered set of role panes. A missing
/// observation poisons the series even when both endpoint readings succeed.
#[test]
fn efficiency_footprint_binds_identity_and_excludes_idle_from_the_peak() {
    use crate::probe::efficiency::Footprints;
    let mut trace = Footprints::default();
    trace.observe(Some(100));
    trace.observe(Some(300));
    trace.observe(Some(250));
    assert_eq!(trace.peak(), Some(300));
    trace.observe(None);
    trace.observe(Some(400));
    assert_eq!(trace.peak(), None);
    let (mut probe, pane) = typing_probe("S2", "default");
    probe.role_panes = vec![pane];
    assert!(probe.efficiency_owners_match(&[pane]));
    assert!(!probe.efficiency_owners_match(&[pane + 1]));
    assert!(!probe.efficiency_owners_match(&[pane, pane]));
    probe.role_panes.push(pane);
    assert!(!probe.efficiency_owners_match(&[pane, pane]));
}

/// Drive the actual GO and terminal reads against one small flood. A missing sentinel
/// must not become planned bytes, and an idle sample must never replace the workload peak.
#[test]
fn efficiency_flood_receipt_tracks_the_same_live_process_and_pane_through_idle() {
    for complete in [false, true] {
        let (mut probe, pane) = typing_probe("S3", "default");
        Arc::make_mut(&mut probe.plan).roles[0] = Workload::Flood { lines: 2, bulk_bytes: 0 };
        probe.role_panes = vec![pane];
        probe.ready_rows[0] = Some(0);
        probe.sentinels = vec![workload::sentinel_line(0, "nonce")];
        let parser = Arc::clone(&probe.role_pane(0).unwrap().parser);
        parser.lock().advance(b"READY 0\r\n");
        probe.release_roles(false, |_, _| Ok(())).unwrap();
        parser.lock().advance(b"y\r\ny\r\n");
        if complete {
            parser.lock().advance(b"PERF_DONE 0 nonce\r\n");
        }
        probe.finish_efficiency("flood", Duration::from_secs(1));
        let receipt = serde_json::to_value(probe.efficiency.as_ref().unwrap()).unwrap();
        assert_eq!(receipt["pid"], std::process::id());
        assert_eq!(receipt["panes"], json!([pane]));
        assert_eq!(receipt["load_bytes"].as_u64(), complete.then_some(4));
        assert!(receipt["idle_ns"].is_null());
        probe.finish_efficiency("idle", Duration::from_secs(60));
        let settled = serde_json::to_value(probe.efficiency.as_ref().unwrap()).unwrap();
        assert_eq!(settled["idle_ns"], 60_000_000_000_u64);
        assert_eq!(settled["peak_bytes"], receipt["peak_bytes"]);
        assert_eq!(settled["cpu_ns"], receipt["cpu_ns"]);
        if !cfg!(target_os = "macos") {
            assert!(settled["idle_bytes"].is_null());
        }
        probe.role_panes[0] += 1;
        probe.finish_efficiency("idle", Duration::from_secs(60));
        assert!(probe.efficiency.is_none());
    }
}

/// Peak is a process high-water mark, not a current snapshot. CPU needs a strictly positive checked delta.
#[test]
fn pane_matrix_resources_and_percentiles_are_checked() {
    assert_eq!(rss_bytes(123, false), Some(123));
    assert_eq!(rss_bytes(123, true), Some(125_952));
    for value in [-1, 0, i64::MAX] {
        assert_eq!(rss_bytes(value, true), None);
    }
    assert!(peak_rss_bytes().is_some_and(|value| value > 0));
    let mut trace = Matrix::new(MatrixCell::parse("1:quiet").unwrap());
    let start = Instant::now();
    trace.start(start, 100, Duration::from_secs(2));
    assert!(trace.stop(200, Duration::from_secs(1), 1000).is_err());
    assert!(trace.stop(200, Duration::from_secs(2), 1000).is_err());
    assert!(trace.stop(90, Duration::from_secs(3), 1000).is_err());
    assert!(trace.stop(200, Duration::from_secs(3), 0).is_err());
    trace.stop(200, Duration::from_secs(3), 1000).unwrap();
    assert_eq!(trace.document()["cpu_s"], 1.0);
    assert_eq!(trace.document()["peak_rss_bytes"], 1000);
    assert!(trace.problem().is_some());
    let mut values: Vec<u64> = (1..=600).rev().collect();
    assert_eq!(percentiles(&mut values), Some((570, 594)));
    assert_eq!(percentiles(&mut []), None);
}
