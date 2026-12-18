//! Hosted Linux admission and evidence for the driver's isolated X11 display.

use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::{json, Value};
use std::fs;

#[cfg(target_os = "linux")]
pub(super) fn admit(request: &RunArgs, counter: Option<fn() -> u64>) -> Result<(), String> {
    check_request(request, counter)?;
    let driver =
        // SAFETY: getppid takes no arguments and returns this process's current parent.
        unsafe { libc::getppid() };
    #[cfg(not(test))]
    let get = |key: &str| std::env::var_os(key).map(|value| value.to_string_lossy().into_owned());
    // The CLI refusal test must see a missing host even when libtest runs on a hosted runner.
    #[cfg(test)]
    let get = |_: &str| None;
    check_host(get, |pid, display| owns_display(Path::new("/proc"), driver, pid, display))
}

fn check_request(request: &RunArgs, counter: Option<fn() -> u64>) -> Result<(), String> {
    let allowed = match request.matrix {
        Some(cell) => {
            let plan = cell.plan();
            !request.short && (request.scenario, request.variant) == (plan.scenario, plan.variant)
        }
        None => {
            request.short
                && matches!(request.scenario, "S2" | "S3" | "S7")
                && request.variant == "default"
        }
    };
    if !allowed
        || !request.managed
        || request.laps
        || request.counters
        || request.capture_delivery
        || counter.is_some()
        || !request.harness_hash.as_ref().is_some_and(|hash| {
            hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        // When: the request is not a timed driver run, Linux has no comparable measurement to make.
        return Err("Linux requires managed short S2/S3/S7 default or a full pane matrix cell, a full harness hash and no extra modes".into());
    }
    Ok(())
}

fn check_host(
    get: impl Fn(&str) -> Option<String>,
    owned: impl FnOnce(i32, &str) -> bool,
) -> Result<(), String> {
    for (key, expected) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("WINIT_X11_SCALE_FACTOR", "1"),
        ("WGPU_BACKEND", "vulkan"),
    ] {
        if get(key).as_deref() != Some(expected) {
            return Err(format!("Linux requires {key}={expected}"));
        }
    }
    let display = get("DISPLAY").ok_or("missing DISPLAY")?;
    let pid = get("SONICTERM_PERF_XVFB_PID")
        .and_then(|text| text.parse::<i32>().ok())
        .filter(|pid| *pid > 1)
        .ok_or("missing or invalid Xvfb pid")?;
    if !display.strip_prefix(':').is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
    }) || get("SONICTERM_PERF_X11_DISPLAY").as_ref() != Some(&display)
        || get("WAYLAND_DISPLAY").is_some()
        || get("WAYLAND_SOCKET").is_some()
        || !owned(pid, &display)
    {
        // When: DISPLAY cannot be bound to the driver's Xvfb, no other session may be used.
        return Err("Linux requires a driver-owned local Xvfb display without Wayland".into());
    }
    let drivers = get("VK_DRIVER_FILES");
    let legacy = get("VK_ICD_FILENAMES");
    let icd = drivers.as_ref().or(legacy.as_ref()).ok_or("no Vulkan ICD")?;
    if legacy.as_ref().is_some_and(|other| other != icd)
        || !icd
            .strip_prefix("/usr/share/vulkan/icd.d/lvp_icd")
            .is_some_and(|suffix| suffix.ends_with(".json") && !suffix.contains(['/', ':']))
    {
        // When: the loader can choose a different driver, the renderer is not pinned to lavapipe.
        return Err("Linux requires a single system lavapipe ICD".into());
    }
    Ok(())
}

/// Xvfb chooses its display with -displayfd. Match the actual listener to a live sibling's open fd.
fn owns_display(root: &Path, driver: i32, pid: i32, display: &str) -> bool {
    let server = root.join(pid.to_string());
    if driver <= 1
        || !fs::read_link(server.join("exe")).is_ok_and(|exe| exe == Path::new("/usr/bin/Xvfb"))
        || !fs::read_to_string(server.join("status"))
            .is_ok_and(|status| status.lines().any(|line| line == format!("PPid:\t{driver}")))
    {
        // When: the server has exited or has another parent, its display is not the driver's.
        return false;
    }
    let Ok(sockets) = fs::read_to_string(root.join("net/unix")) else { return false };
    let socket = format!("/tmp/.X11-unix/X{}", &display[1..]);
    sockets.lines().any(|line| {
        let mut fields = line.split_ascii_whitespace();
        let Some(inode) = fields.nth(6) else { return false };
        fields.next() == Some(socket.as_str())
            && fs::read_dir(server.join("fd")).is_ok_and(|entries| {
                let target = PathBuf::from(format!("socket:[{inode}]"));
                entries
                    .flatten()
                    .any(|entry| fs::read_link(entry.path()).is_ok_and(|link| link == target))
            })
    })
}

pub(super) fn make_fifo(marker: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(marker.as_os_str().as_bytes())?;
    let result =
        // SAFETY: name is a live NUL-terminated path; mkfifo does not retain the pointer.
        unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn cpu_times() -> (f64, f64) {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    let result =
        // SAFETY: usage is writable, aligned storage for the platform's complete rusage.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if result != 0 {
        // When: getrusage fails, NaN propagates through subtraction, serializes as null and invalidates the run.
        return (f64::NAN, f64::NAN);
    }
    let usage =
        // SAFETY: successful getrusage initialized usage, including both timevals.
        unsafe { usage.assume_init() };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    (seconds(usage.ru_utime), seconds(usage.ru_stime))
}

pub(super) fn valid_cpu(user_s: f64, system_s: f64) -> bool {
    [user_s, system_s].into_iter().all(|delta| delta.is_finite() && delta >= 0.0)
}

/// The driver's monotonic clock domain, not wall time or an Instant relative to this process.
fn monotonic_ns() -> Option<u64> {
    let mut stamp = std::mem::MaybeUninit::<libc::timespec>::uninit();
    let result =
        // SAFETY: stamp points to writable timespec storage for the duration of clock_gettime.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, stamp.as_mut_ptr()) };
    if result != 0 {
        return None;
    }
    let stamp =
        // SAFETY: clock_gettime succeeded and initialized both members of stamp.
        unsafe { stamp.assume_init() };
    u64::try_from(stamp.tv_sec)
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(stamp.tv_nsec).ok()?)
}

#[derive(serde::Serialize)]
struct Identity {
    pid: u32,
    xid: u32,
    display: String,
}

/// Only the real Linux launch installs this state; a headless probe can inject it explicitly.
#[derive(Default)]
pub(super) struct Linux {
    window: Option<Identity>,
    native_focus: bool,
    pending_position: bool,
    native_focused_at_go: bool,
    has_focus_at_go: bool,
    focus_lost: bool,
    pub(super) go_ns: Option<u64>,
    pub(super) go_instant: Option<Instant>,
    end_ns: Option<u64>,
    phase_start_seq: std::collections::BTreeMap<&'static str, u64>,
    pub(super) present_deadline: Option<Instant>,
    flood: Option<Flood>,
    scroll: Option<Scroll>,
}

impl Linux {
    pub(super) fn publish_window(&mut self, scratch: &Path, window: &Window) -> Result<(), String> {
        let handle = window.window_handle().ok().map(|handle| handle.as_raw());
        self.identify(scratch, handle, &std::env::var("DISPLAY").map_err(|_| "lost DISPLAY")?)
    }

    fn identify(
        &mut self,
        scratch: &Path,
        handle: Option<RawWindowHandle>,
        display: &str,
    ) -> Result<(), String> {
        let xid = match handle {
            Some(RawWindowHandle::Xlib(handle)) => u32::try_from(handle.window).ok(),
            Some(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
            _ => None,
        }
        .filter(|xid| *xid != 0)
        .ok_or("main window has no X11 identity")?;
        let identity = Identity { pid: std::process::id(), xid, display: display.to_owned() };
        write_atomic(&scratch.join("linux-window.json"), json!(identity).to_string().as_bytes())
            .map_err(|error| format!("write linux-window.json: {error}"))?;
        self.window = Some(identity);
        Ok(())
    }

    /// Called only from the outer callback, before native focus is dropped rather than forwarded.
    pub(super) fn observe(&mut self, source: Dispatch, main: bool, event: &WindowEvent) {
        if source != Dispatch::Native || !main {
            // When: the edge is synthetic or belongs to another window, it proves nothing about X11 focus.
            return;
        }
        if let WindowEvent::Focused(focused) = event {
            self.native_focus = *focused;
            self.focus_lost |= self.go_ns.is_some() && self.end_ns.is_none() && !focused;
        }
        // XInput emits a position immediately after Enter or FocusIn, possibly across a modifier reset.
        match event {
            WindowEvent::Focused(true) | WindowEvent::CursorEntered { .. } => {
                self.pending_position = self.go_ns.is_none()
            }
            WindowEvent::CursorMoved { .. } | WindowEvent::ModifiersChanged(_) => {}
            _ => self.pending_position = false,
        }
    }

    pub(super) fn pointer_rest(
        &mut self,
        pointer: &mut waits::NativePointer,
        event: &WindowEvent,
    ) -> bool {
        let WindowEvent::CursorMoved { position, .. } = event else { return false };
        std::mem::take(&mut self.pending_position)
            && self.go_ns.is_none()
            && pointer.startup_position((position.x, position.y))
    }

    pub(super) fn ready(&self, has_focus: bool) -> bool {
        self.window.is_some() && self.native_focus && has_focus
    }

    fn marker(&self, scratch: &Path, file: &str, stamp: u64) -> Result<(), String> {
        let window = self.window.as_ref().ok_or("missing main window identity")?;
        let marker = json!({"pid":window.pid, "xid":window.xid, "monotonic_ns":stamp});
        write_atomic(&scratch.join(file), marker.to_string().as_bytes())
            .map_err(|error| format!("write {file}: {error}"))
    }

    fn begin(&mut self, scratch: &Path, has_focus: bool, stamp: Option<u64>) -> Result<(), String> {
        self.native_focused_at_go = self.native_focus;
        self.has_focus_at_go = has_focus;
        if !self.ready(has_focus) {
            return Err("main X11 window not focused at GO".into());
        }
        let stamp = stamp.ok_or("missing monotonic clock at GO")?;
        // Pair the two monotonic clocks before filesystem latency can shift the trace.
        let instant = Instant::now();
        self.marker(scratch, "linux-go.json", stamp)?;
        self.go_instant = Some(instant);
        self.go_ns = Some(stamp);
        Ok(())
    }

    fn end(&mut self, scratch: &Path, stamp: Option<u64>) -> Result<(), String> {
        let start = self.go_ns.ok_or("no Linux GO marker")?;
        let stamp = stamp.filter(|stamp| *stamp > start).ok_or("invalid monotonic end clock")?;
        self.end_ns = Some(stamp);
        self.marker(scratch, "linux-end.json", stamp)?;
        if self.focus_lost {
            return Err("main X11 window lost focus during measurement".into());
        }
        Ok(())
    }

    pub(super) fn finish_matrix(&mut self, scratch: &Path) -> Result<u64, String> {
        self.end(scratch, monotonic_ns())?;
        self.end_ns.ok_or_else(|| "no Linux matrix end clock".into())
    }

    fn document(&self) -> Value {
        let mut document = json!({"window":self.window, "go_ns":self.go_ns, "end_ns":self.end_ns,
            "native_focused_at_go":self.native_focused_at_go, "has_focus_at_go":self.has_focus_at_go,
            "focus_lost":self.focus_lost, "phase_start_seq":self.phase_start_seq});
        if let Some(flood) = &self.flood {
            document["flood"] = json!(flood);
        }
        if let Some(scroll) = &self.scroll {
            document["scroll"] = json!(scroll);
        }
        document
    }
}

impl Probe {
    pub(super) fn linux_go(&mut self) -> Result<(), String> {
        if let Some(state) = self.linux.as_mut() {
            let focused = self.app.main_window().is_some_and(|window| window.has_focus());
            state.begin(&self.scratch, focused, monotonic_ns())?;
        }
        Ok(())
    }

    pub(super) fn linux_end(
        &mut self,
        status: Status,
        reason: Option<String>,
    ) -> (Status, Option<String>) {
        let Some(state) = self.linux.as_mut() else { return (status, reason) };
        if self.plan.matrix.is_some() && state.end_ns.is_some() {
            // When: the measured matrix phase wrote its own boundary, teardown cannot move it.
            return (status, reason);
        }
        let end = state.end(&self.scratch, monotonic_ns());
        if let (Status::Valid, Err(problem)) = (status, end) {
            // When: end evidence fails, revoke success without reclassifying a timeout or blocked run.
            return (Status::Invalid, Some(problem));
        }
        (status, reason)
    }

    pub(super) fn result_document(&self, result: &RunResult) -> Value {
        let mut document = result.to_json();
        if let Some(state) = &self.linux {
            document["linux"] = state.document();
        }
        document
    }
}

#[derive(serde::Serialize)]
struct Flood {
    ready_row: Option<u64>,
    sentinel_row: Option<u64>,
    verified: bool,
}

#[derive(Default, serde::Serialize)]
struct Scroll {
    history_seq: Option<u64>,
    live_seq: Option<u64>,
}

fn required(scenario: &str) -> &'static [&'static str] {
    match scenario {
        "S2" | "S13" => &["typing"],
        "S3" => &["flood"],
        "S7" => &["print", "scroll"],
        _ => &[],
    }
}

impl Probe {
    /// Snapshot the actual renderer before any action, including release of a blocked role.
    pub(super) fn linux_phase_start(&mut self, phase: &PhaseSpec) {
        if self.linux.is_none() || !required(self.plan.scenario).contains(&phase.name) {
            // When: startup or a hold is unmeasured, it needs no presentation evidence.
            return;
        }
        let frames = self.frame_count();
        let state = self.linux.as_mut().expect("Linux measurement");
        state.phase_start_seq.insert(phase.name, frames);
        if phase.name == "scroll" {
            state.scroll = Some(Scroll::default());
        }
        if phase.name == "flood" {
            state.flood =
                Some(Flood { ready_row: self.ready_rows[0], sentinel_row: None, verified: false });
        }
    }

    /// Read the pane only on a main redraw that advanced the renderer, never on a wheel tick.
    pub(super) fn linux_present(&mut self, seq: u64) {
        if self.meter.as_ref().is_none_or(|meter| meter.name != "scroll") {
            return;
        }
        let Some(retained) = self.scrollback_rows_retained.filter(|rows| *rows > 0) else { return };
        let Some(top) = self.role_pane(0).map(|pane| pane.viewport_top_abs) else { return };
        let Some(scroll) = self.linux.as_mut().and_then(|state| state.scroll.as_mut()) else {
            return;
        };
        match top {
            Some(top) if top < retained => {
                scroll.history_seq.get_or_insert(seq);
            }
            None if scroll.history_seq.is_some_and(|history| history < seq) => {
                scroll.live_seq.get_or_insert(seq);
            }
            _ => {}
        }
    }

    /// Once the normal endpoint is met, give a pending presentation the existing first-frame bound.
    pub(super) fn linux_wait(&mut self, phase: &PhaseSpec, now: Instant) -> Result<bool, String> {
        let Some(state) = self.linux.as_mut() else { return Ok(false) };
        let Some(start) = state.phase_start_seq.get(phase.name) else { return Ok(false) };
        let presented = self
            .meter
            .as_ref()
            .and_then(|meter| meter.present.first)
            .is_some_and(|(_, first)| first > *start);
        if presented
            && (phase.name != "scroll"
                || state.scroll.as_ref().is_some_and(|scroll| scroll.live_seq.is_some()))
        {
            state.present_deadline = None;
            return Ok(false);
        }
        let deadline = state.present_deadline.get_or_insert(now + FIRST_PRESENT_WAIT);
        if now >= *deadline {
            return Err(format!("{} lacked required Linux presentation evidence", phase.name));
        }
        Ok(true)
    }

    /// The same retained-tail oracle as ConPTY, plus the workload's exact geometry and bytes.
    pub(super) fn linux_flood(&mut self) -> Option<String> {
        self.linux.as_ref()?.flood.as_ref()?;
        let failure = if self.sentinel_roles == [0] {
            self.flood_problem(
                0,
                if self.plan.short { 200_000 } else { 2_000_000 },
                &workload::fixtures(&self.plan),
            )
        } else {
            Some("missing Linux flood role".into())
        };
        let flood = self.linux.as_mut()?.flood.as_mut()?;
        flood.sentinel_row = self.sentinel_rows[0];
        let failure =
            failure.or_else(|| flood.problem(self.grid, self.throughput, self.plan.short));
        flood.verified = failure.is_none();
        failure
    }

    /// Reconcile final records independently of completion events; partial phases cannot pass.
    pub(super) fn linux_problem(&self) -> Option<String> {
        let state = self.linux.as_ref()?;
        for name in required(self.plan.scenario) {
            let Some(phase) = self.phases.iter().find(|phase| phase.name == *name) else {
                return Some(format!("missing Linux phase {name}"));
            };
            let (Some(start), Some(first), Some(last)) =
                (state.phase_start_seq.get(name), phase.first_present_seq, phase.last_present_seq)
            else {
                return Some(format!("missing Linux presentation in {name}"));
            };
            if *start >= first || first > last || phase.presented_frames == 0 {
                return Some(format!("invalid Linux presentation range in {name}"));
            }
            if *name == "scroll" {
                let pair = state
                    .scroll
                    .as_ref()
                    .and_then(|scroll| scroll.history_seq.zip(scroll.live_seq));
                if self.scrollback_rows_retained.unwrap_or_default() == 0
                    || !pair.is_some_and(|(history, live)| {
                        first <= history && history < live && live <= last
                    })
                {
                    return Some("missing ordered history and live scroll frames".into());
                }
            }
        }
        match self.plan.scenario {
            "S2" if !typing_verified(&self.samples) => {
                Some("Linux needs 200 reconciled samples and a credited echo".into())
            }
            "S3" => match &state.flood {
                Some(flood) if flood.verified => {
                    flood.problem(self.grid, self.throughput, self.plan.short)
                }
                _ => Some("Linux flood delivery not verified".into()),
            },
            _ => None,
        }
    }
}

impl Flood {
    fn problem(
        &self,
        grid: Option<(u16, u16)>,
        throughput: Option<Throughput>,
        short: bool,
    ) -> Option<String> {
        let (Some((cols, _)), Some(ready), Some(sentinel)) =
            (grid, self.ready_row, self.sentinel_row)
        else {
            return Some("missing flood geometry".into());
        };
        let factor = if short { 1 } else { 10 };
        if cols == 0
            || !throughput.is_some_and(|rate| {
                rate.bytes == 5_642_880 * factor && rate.seconds.is_finite() && rate.seconds > 0.0
            })
        {
            return Some("invalid flood width, bytes or elapsed time".into());
        }
        row_count_mismatch(
            ready,
            sentinel,
            factor * (200_000 + 40_960 * 127_u64.div_ceil(u64::from(cols))),
        )
    }
}

/// Counts and coverage are serialized from these same samples, not from an independent counter.
fn typing_verified(samples: &[LatencySample]) -> bool {
    samples.len() == 200
        && samples.iter().any(|sample| sample.reason == crate::record::CREDITED)
        && samples.iter().all(|sample| {
            sample.inject_unix_s.is_finite()
                && sample.inject_unix_s >= 0.0
                && (sample.reason == crate::record::CREDITED) == sample.latency_ms.is_some()
                && sample.latency_ms.is_none_or(|latency| latency.is_finite() && latency >= 0.0)
        })
}

#[cfg(test)]
#[path = "probe_linux_tests.rs"]
mod probe_linux_tests;
