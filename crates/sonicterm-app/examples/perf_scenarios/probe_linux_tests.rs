//! Headless checks for the managed X11 probe. Never change the process environment.

use super::*;
use crate::probe::probe_tests::ScratchDir;
use crate::probe::RunArgs;

fn request() -> RunArgs {
    RunArgs {
        scenario: "S2",
        variant: "default",
        short: true,
        managed: true,
        harness_hash: Some("af".repeat(32)),
        laps: false,
        counters: false,
        matrix: None,
        capture_delivery: false,
        scratch: "unused".into(),
    }
}

#[test]
fn only_the_managed_short_default_workloads_can_open_a_linux_window() {
    // The shared parser also accepts Mac variants, abbreviated hashes and allocation runs.
    for scenario in ["S1", "S2", "S3", "S7", "S10", "S12", "S13"] {
        assert!(check_request(&RunArgs { scenario, ..request() }, None).is_ok(), "{scenario}");
    }
    assert!(check_request(&request(), Some(|| 0)).is_err());
    for rejected in [
        RunArgs { scenario: "S11", ..request() },
        RunArgs { variant: "spawn", ..request() },
        RunArgs { scenario: "S1", variant: "startup", ..request() },
        RunArgs { scenario: "S10", variant: "sync", ..request() },
        RunArgs { managed: false, ..request() },
        RunArgs { short: false, ..request() },
        RunArgs { laps: true, ..request() },
        RunArgs { counters: true, ..request() },
        RunArgs { capture_delivery: true, ..request() },
        RunArgs { harness_hash: None, ..request() },
        RunArgs { harness_hash: Some("ab".into()), ..request() },
        RunArgs { harness_hash: Some("gg".repeat(32)), ..request() },
    ] {
        assert!(check_request(&rejected, None).is_err(), "{rejected:?}");
    }
}

/// Dedicated full plans still require the managed binary and never widen ordinary Linux admission.
#[test]
fn pane_matrix_linux_has_a_separate_full_admission() {
    let matrix = RunArgs {
        scenario: "S13",
        short: false,
        matrix: Some(scenarios::MatrixCell::parse("2:one").unwrap()),
        ..request()
    };
    assert!(check_request(&matrix, None).is_ok());
    assert!(check_request(&matrix, Some(|| 0)).is_err());
    assert!(check_request(&RunArgs { short: true, ..matrix.clone() }, None).is_err());
    assert!(check_request(&RunArgs { matrix: None, ..matrix }, None).is_err());
}

#[test]
fn hosted_x11_requires_one_lavapipe_manifest_and_the_matching_live_display() {
    // Inject the driver's controls and liveness check; never set hosted variables on the host.
    let icd = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json";
    let controls = [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("DISPLAY", ":71"),
        ("SONICTERM_PERF_X11_DISPLAY", ":71"),
        ("SONICTERM_PERF_XVFB_PID", "213"),
        ("WINIT_X11_SCALE_FACTOR", "1"),
        ("WGPU_BACKEND", "vulkan"),
        ("VK_DRIVER_FILES", icd),
        ("VK_ICD_FILENAMES", icd),
    ];
    let check = |key: &str, value: Option<&str>, alive: bool| {
        check_host(
            |name| {
                if name == key {
                    return value.map(String::from);
                }
                controls.iter().find(|entry| entry.0 == name).map(|entry| entry.1.to_owned())
            },
            |pid, display| alive && pid == 213 && display == ":71",
        )
    };
    assert!(check("", None, true).is_ok());
    assert!(check("", None, false).is_err());
    for (key, _) in controls {
        assert_eq!(check(key, None, true).is_ok(), key.starts_with("VK_"), "{key}");
    }
    for (key, value) in [
        ("GITHUB_ACTIONS", "false"),
        ("RUNNER_ENVIRONMENT", "self-hosted"),
        ("DISPLAY", "remote:71"),
        ("SONICTERM_PERF_X11_DISPLAY", ":72"),
        ("SONICTERM_PERF_XVFB_PID", "0"),
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("WAYLAND_SOCKET", "3"),
        ("WINIT_X11_SCALE_FACTOR", "2"),
        ("WGPU_BACKEND", "gl"),
        ("VK_DRIVER_FILES", "/tmp/lvp_icd.fake.json"),
        ("VK_ICD_FILENAMES", "other.json"),
    ] {
        assert!(check(key, Some(value), true).is_err(), "{key}");
    }
    // Either loader key can pin the driver; omitting both must not fall back to discovery.
    for manifest in [None, Some("/tmp/other.json")] {
        assert!(check_host(
            |name| match name {
                "VK_ICD_FILENAMES" | "VK_DRIVER_FILES" => manifest.map(String::from),
                _ => controls.iter().find(|entry| entry.0 == name).map(|entry| entry.1.to_owned()),
            },
            |_, _| true
        )
        .is_err());
    }
}

#[test]
fn the_driver_must_own_the_xvfb_process_serving_this_display() {
    // A live but unrelated X server or a stale display number cannot authorize the run.
    use std::os::unix::fs::symlink;
    let scratch = ScratchDir::new("linux-proc");
    let root = &scratch.path;
    std::fs::create_dir_all(root.join("213/fd")).unwrap();
    std::fs::create_dir(root.join("net")).unwrap();
    symlink("/usr/bin/Xvfb", root.join("213/exe")).unwrap();
    std::fs::write(root.join("213/status"), "Name:\tXvfb\nPPid:\t112\n").unwrap();
    std::fs::write(root.join("net/unix"), "000: 02 00 10000 01 01 234 /tmp/.X11-unix/X71\n")
        .unwrap();
    assert!(!owns_display(root, 112, 213, ":71"));
    symlink("socket:[234]", root.join("213/fd/7")).unwrap();
    assert!(owns_display(root, 112, 213, ":71"));
    assert!(!owns_display(root, 114, 213, ":71"));
    assert!(!owns_display(root, 112, 213, ":7"));
    std::fs::remove_file(root.join("213/exe")).unwrap();
    assert!(!owns_display(root, 112, 213, ":71"));
}

#[test]
fn cpu_failures_and_backwards_deltas_never_become_idle_time() {
    // A failed system call has no valid delta; zero is valid only for a successful reading.
    assert!(valid_cpu(0.0, 0.01));
    assert!(!valid_cpu(f64::NAN, 0.0));
    assert!(!valid_cpu(0.1, -0.01));
    assert!(!valid_cpu(f64::INFINITY, 0.1));
}

#[test]
fn fifo_creation_is_exclusive_and_does_not_need_a_helper_process() {
    // The role's shell tests for a real FIFO before opening its end.
    use std::os::unix::fs::FileTypeExt;
    let scratch = ScratchDir::new("linux-fifo");
    let marker = scratch.path.join("go");
    make_fifo(&marker).unwrap();
    assert!(marker.metadata().unwrap().file_type().is_fifo());
    assert!(make_fifo(&marker).is_err());
}

use crate::probe::probe_tests::typing_probe;
use raw_window_handle::{RawWindowHandle, XcbWindowHandle, XlibWindowHandle};
use serde_json::{json, Value};

fn identity() -> RawWindowHandle {
    RawWindowHandle::Xlib(XlibWindowHandle::new(27))
}

fn read_marker(scratch: &ScratchDir, file: &str) -> Value {
    serde_json::from_slice(&fs::read(scratch.path.join(file)).unwrap()).unwrap()
}

#[test]
fn only_the_native_main_window_can_satisfy_both_focus_checks() {
    // The app's synthetic setup edge and a second window's real focus cannot release GO.
    let scratch = ScratchDir::new("linux-focus");
    let mut state = Linux::default();
    state.identify(&scratch.path, Some(identity()), ":71").unwrap();
    let focus = WindowEvent::Focused(true);
    state.observe(Dispatch::Harness, true, &focus);
    state.observe(Dispatch::Native, false, &focus);
    assert!(!state.ready(true));
    assert!(state.begin(&scratch.path, true, Some(100)).is_err());
    state.observe(Dispatch::Native, true, &focus);
    assert!(!state.ready(false));
    assert!(state.ready(true));
    assert!(state.begin(&scratch.path, false, Some(100)).is_err());
    assert!(!scratch.path.join("linux-go.json").exists());
    state.begin(&scratch.path, true, Some(100)).unwrap();
    let lost = WindowEvent::Focused(false);
    state.observe(Dispatch::Native, false, &lost);
    state.observe(Dispatch::Harness, true, &lost);
    assert!(!state.focus_lost);
    state.observe(Dispatch::Native, true, &lost);
    state.observe(Dispatch::Native, true, &focus);
    assert!(state.focus_lost);
    assert!(state.end(&scratch.path, Some(200)).is_err());
    assert_eq!(read_marker(&scratch, "linux-end.json")["monotonic_ns"], 200);
}

#[test]
fn markers_bind_the_same_native_identity_and_monotonic_interval_as_the_report() {
    // The watcher must never read a partial file, or see a different XID at either boundary.
    let scratch = ScratchDir::new("linux-markers");
    for handle in [identity(), RawWindowHandle::Xcb(XcbWindowHandle::new(27.try_into().unwrap()))] {
        let mut state = Linux::default();
        state.identify(&scratch.path, Some(handle), ":71").unwrap();
        state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
        state.begin(&scratch.path, true, Some(200)).unwrap();
        state.end(&scratch.path, Some(300)).unwrap();
        let pid = std::process::id();
        let window = json!({"pid":pid,"xid":27,"display":":71"});
        assert_eq!(read_marker(&scratch, "linux-window.json"), window);
        for (file, stamp) in [("linux-go.json", 200), ("linux-end.json", 300)] {
            assert_eq!(
                read_marker(&scratch, file),
                json!({"pid":pid,"xid":27,"monotonic_ns":stamp})
            );
            assert!(!scratch.path.join(format!("{file}.tmp")).exists());
        }
        assert_eq!(
            state.document(),
            json!({"window":window,"display_server":"x11","graphics_backend":null,"go_ns":200,"end_ns":300,
            "native_focused_at_go":true,"has_focus_at_go":true,"focus_lost":false,"phase_start_seq":{}})
        );
    }
}

/// The report names the backend the window drew with, so a run through another one is visible.
#[test]
fn the_document_names_the_backend_the_renderer_opened() {
    let state = Linux { graphics_backend: Some("Vulkan"), ..Linux::default() };
    let document = state.document();
    assert_eq!(document["graphics_backend"], "Vulkan");
    assert!(document["display_server"].is_null(), "no window was identified");
}

#[test]
fn invalid_identity_missing_clocks_and_marker_write_failures_are_not_success() {
    // A marker error is a measurement failure, not a synthetic timestamp or a zero XID.
    let scratch = ScratchDir::new("linux-missing");
    let missing = scratch.path.join("absent");
    let mut state = Linux::default();
    for handle in [None, Some(RawWindowHandle::Xlib(XlibWindowHandle::new(0)))] {
        assert!(state.identify(&scratch.path, handle, ":71").is_err());
    }
    assert!(state.identify(&missing, Some(identity()), ":71").is_err());
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
    assert!(!state.ready(true));
    state.identify(&scratch.path, Some(identity()), ":71").unwrap();
    assert!(state.begin(&scratch.path, true, None).is_err());
    assert!(state.begin(&missing, true, Some(100)).is_err());
    state.begin(&scratch.path, true, Some(100)).unwrap();
    assert!(state.end(&scratch.path, None).is_err());
    assert!(state.end(&scratch.path, Some(100)).is_err());
    assert!(state.end(&missing, Some(101)).is_err());
}

#[test]
fn x11_only_drops_the_stationary_position_paired_with_enter_or_focus_before_go() {
    // Winit emits one position at enter and at FocusIn. Motion and unpaired repeats remain input.
    let mut state = Linux::default();
    let mut pointer = waits::NativePointer::default();
    let moved = |left| WindowEvent::CursorMoved {
        device_id: DeviceId::dummy(),
        position: PhysicalPosition::new(left, 45.0),
    };
    assert!(!state.pointer_rest(&mut pointer, &moved(12.0)));
    state.observe(
        Dispatch::Native,
        true,
        &WindowEvent::CursorEntered { device_id: DeviceId::dummy() },
    );
    assert!(state.pointer_rest(&mut pointer, &moved(12.0)));
    assert!(!state.pointer_rest(&mut pointer, &moved(12.0)));
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
    assert!(state.pointer_rest(&mut pointer, &moved(12.0)));
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
    assert!(!state.pointer_rest(&mut pointer, &moved(13.0)));
    state.go_ns = Some(100);
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
    assert!(!state.pointer_rest(&mut pointer, &moved(12.0)));
    assert_eq!(pointer.rest_dropped(), 2);
}

#[test]
fn finalization_keeps_partial_evidence_and_writes_end_once_even_after_focus_loss() {
    // Focus loss alone revokes success even with complete typing evidence and a settled session.
    let (mut probe, scratch) = credited_typing();
    probe.linux.as_mut().unwrap().observe(Dispatch::Native, true, &WindowEvent::Focused(false));
    assert!(probe.finalize_run(Status::Valid, None));
    let marker = read_marker(&scratch, "linux-end.json");
    assert!(!probe.finalize_run(Status::Valid, None));
    let result = probe.result(true);
    assert_eq!(result.status.exit_code(), 3);
    assert!(result.invalid_reason.as_deref().unwrap().contains("lost focus"));
    let document = probe.result_document(&result);
    assert_eq!(document["linux"]["focus_lost"], true);
    assert_eq!(document["linux"]["end_ns"], marker["monotonic_ns"]);
    assert_eq!(read_marker(&scratch, "linux-end.json"), marker);
}

/// Preserve the original failure even when the end marker is unavailable or focus was lost.
fn check_early_outcome(status: Status, code: u8, after_go: bool) {
    let (mut probe, scratch) = ready_probe("S2");
    let reason = format!("{} at {:?}", status.as_str(), probe.stage);
    if after_go {
        let state = probe.linux.as_mut().unwrap();
        state.begin(&scratch.path, true, Some(1)).unwrap();
        open(&mut probe, "typing");
        dispatch(&mut probe, Dispatch::Redraw, 8);
        if status == Status::Timeout {
            probe.linux.as_mut().unwrap().observe(
                Dispatch::Native,
                true,
                &WindowEvent::Focused(false),
            );
        }
    }
    assert!(probe.finalize_run(status, Some(reason.clone())));
    let result = probe.result(true);
    let document = probe.result_document(&result);
    assert_eq!(result.invalid_reason.as_ref(), Some(&reason));
    assert_eq!(document["invalid_reason"], reason);
    assert_eq!(document["linux"]["window"]["xid"], 27);
    assert_eq!(scratch.path.join("linux-end.json").exists(), after_go);
    if after_go {
        assert_eq!(
            document["linux"]["end_ns"],
            read_marker(&scratch, "linux-end.json")["monotonic_ns"]
        );
        assert_eq!(document["linux"]["focus_lost"], status == Status::Timeout);
        assert_eq!(document["phases"][0]["first_present_seq"], 8);
    } else {
        assert!(document["linux"]["go_ns"].is_null());
        assert!(document["linux"]["end_ns"].is_null());
    }
    assert_eq!(document["exit_code"], code);
    assert_eq!(document["status"], status.as_str());
    assert_eq!(result.status, status);
}

#[test]
fn linux_timeout_before_go_preserves_retry_classification() {
    // No GO clock exists during setup, so a missing end marker must not mask a timeout.
    check_early_outcome(Status::Timeout, 4, false);
}

#[test]
fn linux_blocked_before_go_preserves_retry_classification() {
    // An unsupported presenter can block startup before an interval exists.
    check_early_outcome(Status::Blocked, 5, false);
}

#[test]
fn linux_timeout_after_go_preserves_retry_classification() {
    // The timeout wins over a second failure reported by the focus witness.
    check_early_outcome(Status::Timeout, 4, true);
}

#[test]
fn linux_blocked_after_go_preserves_retry_classification() {
    // A clean end marker does not change an already blocked outcome.
    check_early_outcome(Status::Blocked, 5, true);
}

/// A real pane and the short POSIX plan; only the native focus source and renderer counts are injected.
fn ready_probe(scenario: &'static str) -> (Probe, ScratchDir) {
    let (mut probe, pane) = typing_probe(scenario, "default");
    let scratch = ScratchDir::new("linux-measured");
    probe.plan = Arc::new(scenarios::plan(scenario, "default", true).unwrap());
    probe.scratch = scratch.path.clone();
    probe.role_panes = vec![pane];
    probe.grid = probe.app.__test_pane_grid_size(pane);
    probe.driver = DriverState::None;
    probe.test_frames = Some(std::rc::Rc::new(std::cell::Cell::new(7)));
    let mut state = Linux::default();
    state.identify(&scratch.path, Some(identity()), ":71").unwrap();
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
    probe.linux = Some(state);
    (probe, scratch)
}

fn measured(scenario: &'static str) -> (Probe, ScratchDir) {
    let (mut probe, scratch) = ready_probe(scenario);
    probe.linux.as_mut().unwrap().begin(&scratch.path, true, Some(1)).unwrap();
    (probe, scratch)
}

fn open(probe: &mut Probe, name: &str) -> PhaseSpec {
    let phase = probe
        .plan
        .steps
        .iter()
        .find_map(|step| match step {
            Step::Phase(phase) if phase.name == name => Some(phase.clone()),
            _ => None,
        })
        .unwrap();
    probe.linux_phase_start(&phase);
    probe.meter =
        Some(PhaseMeter::start(phase.name, phase.kind, phase.endpoint(), false, None, None));
    phase
}

fn dispatch(probe: &mut Probe, kind: Dispatch, after: u64) {
    let frames = probe.test_frames.clone().unwrap();
    let invocation = Invocation::of(
        InvocationKind::WindowEvent { redraw: kind == Dispatch::Redraw },
        None,
        false,
    );
    probe.forward(&(), kind, invocation, |_, _| frames.set(after));
}

#[test]
fn release_rechecks_window_focus_before_marking_go_or_releasing_any_role() {
    // A native focus edge satisfied READY, but the headless App has no focused window at release.
    let (mut probe, scratch) = ready_probe("S2");
    assert!(probe.linux.as_ref().unwrap().ready(true));
    let error =
        probe.release_roles(false, |_, _| panic!("released an unfocused role")).unwrap_err();
    assert!(error.contains("not focused at GO"), "{error}");
    assert!(probe.go_at.is_none());
    assert!(probe.linux.as_ref().unwrap().go_ns.is_none());
    assert!(!scratch.path.join("linux-go.json").exists());
}

#[test]
fn only_new_main_presents_release_required_phases_and_the_wait_is_bounded() {
    // No redraw, a skipped redraw and another window cannot prove a fresh main presentation.
    // S12 has no idle hold; its covered hold must not wait for a frame either, since it draws none.
    for (scenario, name, quiet) in [
        ("S2", "typing", "idle"),
        ("S3", "flood", "idle"),
        ("S7", "print", "idle"),
        ("S10", "stream", "idle"),
        ("S12", "print", "covered"),
        ("S13", "typing", "idle"),
    ] {
        let (mut probe, _scratch) = measured(scenario);
        let phase = open(&mut probe, name);
        let now = Instant::now();
        assert_eq!(probe.linux_wait(&phase, now), Ok(true));
        dispatch(&mut probe, Dispatch::Redraw, 7);
        dispatch(&mut probe, Dispatch::Native, 8);
        assert_eq!(probe.linux_wait(&phase, now), Ok(true));
        assert!(probe.linux_wait(&phase, now + FIRST_PRESENT_WAIT).is_err());
        dispatch(&mut probe, Dispatch::Redraw, 9);
        assert_eq!(probe.linux_wait(&phase, now), Ok(false));
        probe.finish_meter();
        let record = probe.phases.last().unwrap();
        assert_eq!((record.first_present_seq, record.last_present_seq), (Some(9), Some(9)));
        let idle = open(&mut probe, quiet);
        assert_eq!(probe.linux_wait(&idle, now), Ok(false));
        let document = probe.linux.as_ref().unwrap().document();
        assert_eq!(document["phase_start_seq"], json!({(name):7}));
    }
}

/// A complete typing phase with a single credited dispatch, independent of comparison thresholds.
fn credited_typing() -> (Probe, ScratchDir) {
    let (mut probe, scratch) = measured("S2");
    open(&mut probe, "typing");
    dispatch(&mut probe, Dispatch::Redraw, 8);
    probe.finish_meter();
    probe.samples = vec![LatencySample::uncredited(1.0, "no-candidate"); 200];
    assert!(probe.linux_problem().is_some());
    let now = Instant::now();
    probe.samples[0] = LatencySample::credited(
        1.0,
        now,
        now + Duration::from_millis(1),
        &EchoOutcome::Unsupported,
        false,
    );
    assert_eq!(probe.linux_problem(), None);
    (probe, scratch)
}

#[test]
fn only_a_settled_session_and_finite_nonnegative_phase_cpu_can_finish_valid() {
    // Change a single input after successful finalization; no delivery or focus error can mask it.
    for (settled, user_s, system_s, expected) in [
        (true, 0.0, 0.0, Status::Valid),
        (false, 0.0, 0.0, Status::Invalid),
        (true, f64::NAN, 0.0, Status::Invalid),
        (true, 0.0, -0.01, Status::Invalid),
        (true, f64::INFINITY, 0.0, Status::Invalid),
    ] {
        let (mut probe, _scratch) = credited_typing();
        assert!(probe.finalize_run(Status::Valid, None));
        assert_eq!(probe.outcome, Some((Status::Valid, None)));
        probe.phases[0].cpu_user_s = user_s;
        probe.phases[0].cpu_system_s = system_s;
        let result = probe.result(settled);
        assert_eq!(result.finish_session_settled, settled);
        assert_eq!(result.status, expected, "{settled} {user_s} {system_s}");
        if expected == Status::Invalid {
            assert_eq!(
                result.invalid_reason.as_deref(),
                Some("unsettled session or invalid process CPU reading")
            );
            assert_eq!(probe.result_document(&result)["exit_code"], 3);
        }
    }
}

#[test]
fn valid_completion_requires_both_a_clock_interval_and_a_written_end_marker() {
    // Neither a backwards end clock nor a failed atomic rename may leave an otherwise valid run green.
    for bad_clock in [true, false] {
        let (mut probe, scratch) = credited_typing();
        if bad_clock {
            probe.linux.as_mut().unwrap().go_ns = Some(u64::MAX);
        } else {
            fs::create_dir(scratch.path.join("linux-end.json")).unwrap();
        }
        assert!(probe.finalize_run(Status::Valid, None));
        let result = probe.result(true);
        assert_eq!(result.status, Status::Invalid);
        let expected = if bad_clock { "monotonic end clock" } else { "write linux-end.json" };
        assert!(result.invalid_reason.unwrap().contains(expected));
    }
}

#[test]
fn s2_fresh_grid_credit_requires_a_reconciled_200_sample_population() {
    // The reason, latency, population and presentation sequence must agree independently.
    let (mut probe, _scratch) = credited_typing();
    probe.samples[1].latency_ms = Some(1.0);
    assert!(probe.linux_problem().is_some());
    probe.samples[1].latency_ms = None;
    probe.samples.pop();
    assert!(probe.linux_problem().is_some());
    probe.samples.push(LatencySample::uncredited(1.0, "no-candidate"));
    probe.phases[0].first_present_seq = Some(7);
    assert!(probe.linux_problem().is_some());
    probe.phases[0].first_present_seq = Some(9);
    assert!(probe.linux_problem().is_some());
    probe.phases[0].first_present_seq = Some(8);
    probe.finalize_run(Status::Valid, None);
    assert_eq!(probe.result(true).status, Status::Valid);
}

/// Matrix focus ends at the workload boundary, not after the original control's trailing idle hold.
#[test]
fn pane_matrix_linux_end_marker_is_not_overwritten_by_teardown() {
    let (mut probe, scratch) = measured("S2");
    let cell = scenarios::MatrixCell::parse("1:control-S2").unwrap();
    probe.plan = Arc::new(cell.plan());
    probe.matrix = Some(super::super::matrix::Matrix::new(cell));
    probe.linux.as_mut().unwrap().end(&scratch.path, Some(520)).unwrap();
    probe.linux.as_mut().unwrap().observe(Dispatch::Native, true, &WindowEvent::Focused(false));
    assert!(
        !probe.linux.as_ref().unwrap().focus_lost,
        "the measurement ended before the focus edge"
    );
    let (status, _) = probe.linux_end(Status::Valid, None);
    assert_eq!(status, Status::Valid);
    assert_eq!(read_marker(&scratch, "linux-end.json")["monotonic_ns"], 520);
}

/// A real native focus edge between GO and the workload end revokes the trial even if focus
/// returns. Teardown must preserve that first failed interval and its independently readable marker.
#[test]
fn pane_matrix_linux_focus_loss_survives_refocus_and_teardown() {
    let (mut probe, scratch) = measured("S13");
    let cell = scenarios::MatrixCell::parse("1:quiet").unwrap();
    probe.plan = Arc::new(cell.plan());
    probe.matrix = Some(super::super::matrix::Matrix::new(cell));
    probe.matrix_prepare().unwrap();
    probe.matrix_start().unwrap();
    let state = probe.linux.as_mut().unwrap();
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(false));
    state.observe(Dispatch::Native, true, &WindowEvent::Focused(true));
    assert!(state.focus_lost);
    let problem = probe.matrix_finish().unwrap_err();
    assert_eq!(problem, "main X11 window lost focus during measurement");
    let marker = read_marker(&scratch, "linux-end.json");
    assert!(probe.finalize_run(Status::Invalid, Some(problem.clone())));
    let result = probe.result(true);
    assert_eq!(result.status, Status::Invalid);
    assert_eq!(result.invalid_reason.as_deref(), Some(problem.as_str()));
    let receipt = probe.result_document(&result);
    assert_eq!(receipt["linux"]["focus_lost"], true);
    assert_eq!(receipt["linux"]["end_ns"], marker["monotonic_ns"]);
    assert_eq!(read_marker(&scratch, "linux-end.json"), marker);
}

/// The GO marker's clock, not the later end of file publication, anchors every matrix observation.
#[test]
fn pane_matrix_linux_clock_includes_the_go_marker_publication() {
    let (mut probe, _scratch) = measured("S2");
    let cell = scenarios::MatrixCell::parse("1:control-S2").unwrap();
    probe.plan = Arc::new(cell.plan());
    probe.matrix = Some(super::super::matrix::Matrix::new(cell));
    let after_marker = Instant::now();
    probe.matrix_start().unwrap();
    let stamp = probe.matrix.as_ref().unwrap().stamp(after_marker).unwrap();
    assert!(stamp >= 1);
}

/// The matrix control uses the full wrapped fixture. Neither length can validate the other's rows.
#[test]
fn pane_matrix_linux_full_flood_is_distinct_from_short() {
    let rate = Throughput { bytes: 56_428_800, seconds: 3.0 };
    let full = Flood { ready_row: Some(1), sentinel_row: Some(2_819_202), verified: true };
    assert_eq!(full.problem(Some((80, 20)), Some(rate), false), None);
    assert!(full.problem(Some((80, 20)), Some(rate), true).is_some());
    let (mut probe, _scratch) = measured("S13");
    probe.plan = Arc::new(scenarios::MatrixCell::parse("2:one").unwrap().plan());
    let phase = open(&mut probe, "typing");
    assert_eq!(probe.linux_wait(&phase, Instant::now()), Ok(true));
    assert!(probe.linux_problem().is_some());
}

#[test]
fn s3_checks_actual_wrapped_rows_and_retained_bulk_tail_before_clearing_roles() {
    // Count the evicted prefix without parsing it, then feed the actual retained suffix to the VT.
    for corrupt in [false, true] {
        let (mut probe, _scratch) = measured("S3");
        // Stage::Ready locates the row before the phase takes its baseline.
        probe.ready_rows[0] = Some(0);
        let phase = open(&mut probe, "flood");
        let pane = probe.role_panes[0];
        let files = workload::fixtures(&probe.plan);
        let workload::FixtureBody::Repeated { block, .. } = &files[0].body else { unreachable!() };
        let mut suffix = std::str::from_utf8(&block[block.len() - 128 * 24..])
            .unwrap()
            .replace('\n', "\r\n")
            .into_bytes();
        let sentinel = 1 + 200_000 + 40_960 * 2;
        {
            let mut parser = probe.role_pane(0).unwrap().parser.lock();
            let grid = parser.grid_mut();
            assert_eq!(grid.cols, 80);
            // Each real eviction advances the absolute row used by the protocol scan.
            grid.set_scrollback_limit(1);
            let mut prefix = sentinel - 48;
            while prefix > 0 {
                let rows = prefix.min(u64::from(grid.rows)) as u16;
                grid.scroll_up(rows);
                prefix -= u64::from(rows);
            }
        }
        if corrupt {
            let last = suffix.len() - 129;
            suffix[last] = b'!';
        }
        let main = sonicterm_app::app::synthetic_main_window_id();
        let _ = probe.app.__test_publish_pane_output(main, pane, &suffix);
        let located =
            probe.role_grid(0, |grid| grid.scrollback_evicted() + grid.cursor_absolute_row());
        assert_eq!(located, Some(sentinel));
        probe.sentinel_roles = vec![0];
        probe.sentinel_rows[0] = located;
        let released_at = Instant::now();
        probe.go_at = Some(released_at);
        probe.sentinel_seen[0] = Some(released_at + Duration::from_secs(1));
        dispatch(&mut probe, Dispatch::Redraw, 8);
        let problem = probe.finalize_phase(&phase);
        let document = probe.linux.as_ref().unwrap().document();
        assert_eq!(
            document["flood"],
            json!({"ready_row":0,"sentinel_row":sentinel,"verified":!corrupt})
        );
        if corrupt {
            assert!(problem.unwrap().contains("fixture"));
            assert!(probe.linux_problem().is_some());
        } else {
            assert_eq!(problem, None);
            assert_eq!(probe.linux_problem(), None);
            probe.grid = Some((127, 24));
            assert!(probe.linux_problem().is_some());
            probe.grid = Some((80, 24));
            probe.throughput.as_mut().unwrap().seconds = 0.0;
            assert!(probe.linux_problem().is_some());
            probe.throughput = Some(Throughput { bytes: 5_642_879, seconds: 1.0 });
            assert!(probe.linux_problem().is_some());
        }
    }
}

#[test]
fn end_phase_invalidates_failed_linux_delivery_before_the_conpty_branch() {
    // The S3 fixture exercises finalize_phase; its caller needs a native event loop, so pin the routing here.
    let body = crate::probe::probe_tests::method("end_phase");
    let (_, delivery) =
        body.split_once("if let Some(reason) = self.finalize_phase(phase)").unwrap();
    let (linux, conpty) =
        delivery.split_once("self.finish(event_loop, Status::Blocked, Some(reason))").unwrap();
    let (_, branch) = linux.split_once("if self.linux.is_some() {").unwrap();
    let branch = branch.split_once('}').unwrap().0;
    let (_, after_invalid) = branch.split_once("self.invalidate(event_loop, reason);").unwrap();
    assert!(after_invalid.contains("return;"));
    assert!(!conpty.contains("self.invalidate("));
}

#[test]
fn s7_observes_history_then_live_on_distinct_main_presents_not_wheel_ticks() {
    // The pane moves via the App; no wheel driver is installed to infer success from ticks.
    let (mut probe, _scratch) = measured("S7");
    let pane = probe.role_panes[0];
    open(&mut probe, "print");
    let main = sonicterm_app::app::synthetic_main_window_id();
    let _ = probe.app.__test_publish_pane_output(main, pane, &b"line\r\n".repeat(100));
    dispatch(&mut probe, Dispatch::Redraw, 8);
    probe.finish_meter();
    let phase = open(&mut probe, "scroll");
    probe.scrollback_rows_retained = probe.retained_history(0);
    dispatch(&mut probe, Dispatch::Redraw, 9);
    probe.app.scroll_pane(pane, -3);
    dispatch(&mut probe, Dispatch::Redraw, 9);
    dispatch(&mut probe, Dispatch::Native, 10);
    assert_eq!(probe.linux_wait(&phase, Instant::now()), Ok(true));
    dispatch(&mut probe, Dispatch::Redraw, 11);
    probe.app.scroll_pane(pane, 3);
    dispatch(&mut probe, Dispatch::Redraw, 11);
    assert_eq!(probe.linux_wait(&phase, Instant::now()), Ok(true));
    dispatch(&mut probe, Dispatch::Redraw, 12);
    assert_eq!(probe.linux_wait(&phase, Instant::now()), Ok(false));
    probe.finish_meter();
    let settle = open(&mut probe, "settle");
    assert_eq!(probe.linux_wait(&settle, Instant::now()), Ok(false));
    probe.finish_meter();
    let document = probe.linux.as_ref().unwrap().document();
    assert_eq!(document["phase_start_seq"], json!({"print":7,"scroll":8}));
    assert_eq!(document["scroll"], json!({"history_seq":11,"live_seq":12}));
    assert_eq!(probe.linux_problem(), None);
    probe.phases[1].last_present_seq = Some(11);
    assert!(probe.linux_problem().is_some());
    probe.phases[1].last_present_seq = Some(12);
    probe.scrollback_rows_retained = Some(0);
    assert!(probe.linux_problem().is_some());
    probe.finalize_run(Status::Valid, None);
    assert_eq!(probe.result(true).status, Status::Invalid);
}

#[test]
fn a_matching_flood_count_without_a_retained_tail_is_not_delivery() {
    // The lifetime count can match even when the grid no longer has a line to compare.
    let (mut probe, _scratch) = measured("S3");
    probe.ready_rows[0] = Some(0);
    open(&mut probe, "flood");
    probe.sentinel_roles = vec![0];
    probe.sentinel_rows[0] = Some(281_921);
    probe.throughput = Some(Throughput { bytes: 5_642_880, seconds: 1.0 });
    assert!(probe.linux_flood().is_some());
    assert_eq!(probe.linux.as_ref().unwrap().document()["flood"]["verified"], false);
}
