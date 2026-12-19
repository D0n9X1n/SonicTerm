//! The native part of a hosted trial. The driver independently binds process and display custody.

use super::*;
use crate::scenarios::MatrixCell;
use serde::Serialize;
use serde_json::{json, Value};
use sonicterm_logging::process_report::sample_cpu_time;

// The pinned baseline has no declaration for this head-only Cargo feature. Keep the check local
// to this adapter; the driver verifies the measured SHA and feature set before accepting a trial.
#[allow(unexpected_cfgs)]
mod proof {
    use super::*;

    #[cfg(feature = "perf-presented-echo")]
    pub(super) const SOURCE: &str = "committed";
    #[cfg(not(feature = "perf-presented-echo"))]
    pub(super) const SOURCE: &str = "legacy-guarded";

    #[cfg(feature = "perf-presented-echo")]
    pub(super) fn arm(app: &mut App, sample: &OpenSample) {
        let target = sample.target;
        let identity = sample.identity;
        app.arm_pane_matrix_echo(
            sample.pane,
            (target.abs_row, target.col, target.character),
            (identity.scrollback_evicted, identity.screen_epoch, identity.size_generation),
        );
    }

    #[cfg(not(feature = "perf-presented-echo"))]
    pub(super) fn arm(_app: &mut App, _sample: &OpenSample) {}

    #[cfg(feature = "perf-presented-echo")]
    pub(super) fn marker(
        app: &App,
        sample: &OpenSample,
        _guarded: (u64, u64),
    ) -> Option<(u64, u64)> {
        app.pane_matrix_presented(sample.pane, sample.target.abs_row)
    }

    #[cfg(not(feature = "perf-presented-echo"))]
    pub(super) fn marker(
        _app: &App,
        _sample: &OpenSample,
        guarded: (u64, u64),
    ) -> Option<(u64, u64)> {
        // The baseline collects the main frame from live guards between the two stable observations.
        Some(guarded)
    }
}
use proof::SOURCE as PROOF_SOURCE;

#[derive(Serialize)]
struct Role {
    role: usize,
    pane: u64,
    cols: u16,
    rows: u16,
    loaded: bool,
    alive: bool,
    load_bytes: u64,
    progress_ns: Vec<u64>,
    max_gap_ns: Option<u64>,
    #[serde(skip)]
    origin_row: u64,
}

impl Role {
    fn new(role: usize, pane: u64, (cols, rows): (u16, u16), loaded: bool) -> Self {
        Self {
            role,
            pane,
            cols,
            rows,
            loaded,
            alive: false,
            load_bytes: 0,
            progress_ns: Vec::new(),
            max_gap_ns: None,
            origin_row: 0,
        }
    }

    fn observe(&mut self, stamp: u64, bytes: u64) -> Result<(), String> {
        if bytes < self.load_bytes || self.progress_ns.last().is_some_and(|last| *last >= stamp) {
            return Err(format!("role {} progress regressed", self.role));
        }
        if bytes > self.load_bytes {
            self.progress_ns.push(stamp);
            self.load_bytes = bytes;
        }
        Ok(())
    }

    fn finish(&mut self, start: u64, end: u64, alive: bool) -> Result<(), String> {
        self.alive = alive;
        if !alive || self.rows == 0 || self.cols == 0 || self.pane == 0 {
            return Err(format!("missing live pane for role {}", self.role));
        }
        if self.loaded != (self.load_bytes > 0) {
            return Err(format!("wrong load for role {}", self.role));
        }
        if self.loaded {
            // Include both edges: one isolated burst cannot prove continuous writer progress.
            let mut previous = start;
            let mut longest = 0;
            for stamp in self.progress_ns.iter().copied().chain([end]) {
                let gap = stamp.checked_sub(previous).ok_or("role progress outside measurement")?;
                longest = longest.max(gap);
                previous = stamp;
            }
            self.max_gap_ns = Some(longest);
            if longest > crate::contention::MAX_FLOOD_GAP_MS * 1_000_000 {
                return Err(format!("stalled writer for role {}", self.role));
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Sample {
    index: usize,
    pane: u64,
    input: char,
    route: &'static str,
    inject_ns: u64,
    reason: &'static str,
    echo: Option<Echo>,
    present: Option<Presentation>,
}

#[derive(Serialize)]
struct Echo {
    index: usize,
    pane: u64,
    character: char,
    source: &'static str,
    revision: u64,
    time_ns: u64,
}

#[derive(Serialize)]
struct Presentation {
    source: &'static str,
    index: usize,
    pane: u64,
    revision: u64,
    seq: u64,
    start_ns: u64,
    time_ns: u64,
}

/// Workload boundaries, not startup, trailing holds, or process lifetime.
pub(super) struct Matrix {
    cell: MatrixCell,
    origin: Option<(Instant, u64, Duration)>,
    end_ns: Option<u64>,
    cpu_s: Option<f64>,
    peak_rss_bytes: Option<u64>,
    roles: Vec<Role>,
    samples: Vec<Sample>,
    candidate: Option<(u64, u64)>,
    preexisting: Option<UnattributedReason>,
    last_look: Option<Instant>,
}

impl Matrix {
    pub(super) fn new(cell: MatrixCell) -> Self {
        Self {
            cell,
            origin: None,
            end_ns: None,
            cpu_s: None,
            peak_rss_bytes: None,
            roles: Vec::new(),
            samples: Vec::new(),
            candidate: None,
            preexisting: None,
            last_look: None,
        }
    }

    fn start(&mut self, now: Instant, go_ns: u64, cpu: Duration) {
        self.origin = Some((now, go_ns, cpu));
    }

    pub(super) fn stamp(&self, now: Instant) -> Option<u64> {
        let (origin, go_ns, _) = self.origin?;
        go_ns.checked_add(crate::record::duration_ns(now.checked_duration_since(origin)?)?)
    }

    fn stop(&mut self, end: u64, cpu: Duration, peak: u64) -> Result<(), String> {
        let (_, start, baseline) = self.origin.ok_or("missing matrix GO")?;
        let elapsed = cpu.checked_sub(baseline).ok_or("matrix CPU regressed")?;
        if elapsed.is_zero() || end <= start || peak == 0 {
            return Err("invalid matrix interval, CPU or peak RSS".into());
        }
        self.end_ns = Some(end);
        self.cpu_s = Some(elapsed.as_secs_f64());
        self.peak_rss_bytes = Some(peak);
        Ok(())
    }

    pub(super) fn observe_echo(&mut self, before: EchoSnapshot, at: Instant) {
        if let EchoSnapshot::Read { present: true, revision, .. } = before {
            // When: revision first holds the target, keep the first pre-dispatch observation of that row.
            if self.candidate.is_none_or(|(seen, _)| seen != revision) {
                self.candidate = self.stamp(at).map(|stamp| (revision, stamp));
            }
        }
    }

    fn sample(&self, open: &OpenSample, reason: &'static str) -> Option<Sample> {
        Some(Sample {
            index: self.samples.len(),
            pane: open.pane,
            input: open.target.character,
            route: "window-input",
            inject_ns: self.stamp(open.injected)?,
            reason,
            echo: None,
            present: None,
        })
    }

    fn credit(
        &mut self,
        open: &OpenSample,
        started: Instant,
        ended: Instant,
        marker: Option<(u64, u64)>,
        expected: (u64, u64),
    ) -> Option<()> {
        let (seq, revision) = marker?;
        let (seen, echo_ns) = self.candidate?;
        let mut sample = self.sample(open, crate::record::CREDITED)?;
        let (start_ns, time_ns) = (self.stamp(started)?, self.stamp(ended)?);
        if (seq, revision) != expected
            || seen != revision
            || revision == 0
            || seq == 0
            || !(sample.inject_ns < echo_ns && echo_ns <= start_ns && start_ns <= time_ns)
        {
            return None;
        }
        let (index, pane) = (sample.index, sample.pane);
        sample.echo = Some(Echo {
            index,
            pane,
            character: sample.input,
            source: "pty",
            revision,
            time_ns: echo_ns,
        });
        sample.present = Some(Presentation {
            source: PROOF_SOURCE,
            index,
            pane,
            revision,
            seq,
            start_ns,
            time_ns,
        });
        self.samples.push(sample);
        self.candidate = None;
        Some(())
    }

    pub(super) fn omit(&mut self, open: &OpenSample, reason: UnattributedReason) {
        if let Some(sample) = self.sample(open, reason.as_str()) {
            self.samples.push(sample);
        }
        self.candidate = None;
    }

    pub(super) fn problem(&self) -> Option<String> {
        let (Some((_, go_ns, _)), Some(end_ns)) = (self.origin, self.end_ns) else {
            return Some("incomplete matrix interval".into());
        };
        let plan = self.cell.plan();
        if self.roles.len() != plan.roles.len()
            || self.roles.iter().enumerate().any(|(index, role)| {
                !role.alive
                    || role.role != index
                    || self.roles[..index].iter().any(|other| other.pane == role.pane)
                    || role.loaded
                        != matches!(
                            plan.roles[index],
                            Workload::SustainedFlood | Workload::Flood { .. }
                        )
                    || (role.loaded && role.max_gap_ns.is_none())
            })
        {
            return Some("incomplete matrix role evidence".into());
        }
        if self.cell.inputs() == 0 && self.roles[0].load_bytes != 56_428_800 {
            return Some("incomplete matrix full S3 flood".into());
        }
        let pane = self.roles[self.cell.foreground()].pane;
        let mut previous = None;
        let (mut last_seq, mut last_revision, mut credits) = (0, 0, 0);
        for (index, sample) in self.samples.iter().enumerate() {
            if sample.pane != pane
                || sample.index != index
                || sample.inject_ns < go_ns
                || sample.inject_ns >= end_ns
                || previous.is_some_and(|stamp| stamp >= sample.inject_ns)
                || sample.input != crate::record::typed_character(index as u32)
            {
                return Some(format!(
                    "matrix input {index} is out of order or belongs to another pane"
                ));
            }
            previous = Some(sample.inject_ns);
            if let Some(frame) = &sample.present {
                if frame.seq <= last_seq
                    || frame.revision <= last_revision
                    || frame.time_ns > end_ns
                {
                    return Some(format!("matrix input {index} lacks a fresh presentation"));
                }
                credits += 1;
                last_seq = frame.seq;
                last_revision = frame.revision;
                previous = Some(frame.time_ns);
            }
        }
        (self.samples.len() != self.cell.inputs() || credits * 100 < self.cell.inputs() * 80).then(
            || format!("matrix typing: {credits} credits from {} injections", self.samples.len()),
        )
    }

    fn document(&self) -> Value {
        let mut document = json!({"cell": self.cell.name(), "proof_source": PROOF_SOURCE, "go_ns": self.origin.map(|(_, stamp, _)| stamp),
            "end_ns": self.end_ns, "foreground": self.cell.foreground(), "roles": self.roles,
            "samples": self.samples, "cpu_s": self.cpu_s, "peak_rss_bytes": self.peak_rss_bytes});
        if self.cell.inputs() != 0 {
            let mut times: Vec<_> = self
                .samples
                .iter()
                .filter_map(|sample| sample.present.as_ref()?.time_ns.checked_sub(sample.inject_ns))
                .collect();
            document["credited"] = times.len().into();
            document["omitted"] = (self.samples.len() - times.len()).into();
            if let Some((p95_ns, p99_ns)) = percentiles(&mut times) {
                document["p95_ns"] = p95_ns.into();
                document["p99_ns"] = p99_ns.into();
            }
        }
        document
    }
}

impl Matrix {
    /// For duplex, a grid revision changes as the lower band scrolls. Only the echo row's
    /// content sequence identifies the displayed input independently of those unrelated writes.
    pub(super) fn snapshot(&self, grid: &Grid, target: &EchoTarget) -> EchoSnapshot {
        let present = if self.cell.duplex() {
            workload::duplex::echo_matches(grid, self.samples.len() as u32, target.character)
        } else {
            matches!(snapshot_echo(grid, target), EchoSnapshot::Read { present: true, .. })
        };
        EchoSnapshot::Read {
            present,
            revision: grid.row_content_seq_at_abs(target.abs_row).unwrap_or_default(),
            identity: prompt_identity(grid),
        }
    }
}

/// The same active, visible slot and parser must surround the successful main dispatch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Slot {
    owner: usize,
    top: u64,
    row: u64,
}

impl Probe {
    pub(super) fn matrix_before_input(&mut self, pane: u64, target: &EchoTarget) {
        let Some(trace) = self.matrix.as_mut() else { return };
        let snapshot = self
            .app
            .main_panes()
            .and_then(|panes| panes.get(&pane))
            .and_then(|state| state.parser.try_lock_for(crate::contention::OBSERVE_WAIT))
            .map(|parser| trace.snapshot(parser.grid(), target));
        trace.preexisting = match snapshot {
            None | Some(EchoSnapshot::Busy) => Some(UnattributedReason::LockBusy),
            Some(EchoSnapshot::Read { present: true, .. }) => {
                Some(UnattributedReason::RevisionChanged)
            }
            Some(EchoSnapshot::Read { present: false, .. }) => None,
        };
    }

    pub(super) fn matrix_arm(&mut self) {
        if let Some(sample) = self.open_sample.as_ref() {
            proof::arm(&mut self.app, sample);
        }
    }

    pub(super) fn matrix_slot(
        &self,
        pane: &PaneState,
        grid: &Grid,
        sample: &OpenSample,
    ) -> Option<Slot> {
        let trace = self.matrix.as_ref()?;
        let main = self.app.main()?;
        let tab = main.tab_states.get(main.tabs.active_index())?;
        if self.role_panes.get(trace.cell.foreground()) != Some(&sample.pane)
            || tab.active_pane != sample.pane
            || !tab.tree.contains_pane(sample.pane)
            || tab.tree.zoomed_pane_id().is_some()
            || pane.viewport_top_abs.is_some()
            || sample.target.col >= grid.cols
        {
            return None;
        }
        let top = grid.scrollback_len() as u64;
        let row = sample.target.abs_row.checked_sub(top)?;
        (row < u64::from(grid.rows)).then_some(Slot {
            owner: Arc::as_ptr(&pane.parser) as usize,
            top,
            row,
        })
    }

    pub(super) fn matrix_marker(
        &self,
        observation: &DispatchObservation,
        kind: Dispatch,
        invocation: Invocation,
        frames_before: u64,
        slots: (Option<Slot>, Option<Slot>),
    ) -> Option<(u64, u64)> {
        let sample = self.open_sample.as_ref()?;
        if kind != Dispatch::Redraw
            || invocation.synthetic
            || invocation.window != u64::from(self.main_id?)
            || !matches!(invocation.kind, InvocationKind::WindowEvent { redraw: true })
            || frames_before.checked_add(1) != Some(self.frames)
            || slots.0.is_none()
            || slots.0 != slots.1
            || attribute_dispatch(observation) != Attribution::Credited
            || snapshot_identity_changed(observation, sample.identity)
        {
            return None;
        }
        let EchoSnapshot::Read { present: true, revision, .. } = observation.after else {
            return None;
        };
        proof::marker(&self.app, sample, (self.frames, revision))
    }

    /// A matching PTY candidate still needs proof of the specific row this successful frame committed.
    pub(super) fn matrix_attribute(
        &mut self,
        observation: &DispatchObservation,
        started: Instant,
        ended: Instant,
        marker: Option<(u64, u64)>,
    ) {
        if let (Attribution::Credited, Some(open), Some(trace)) =
            (attribute_dispatch(observation), self.open_sample.as_ref(), self.matrix.as_mut())
        {
            let EchoSnapshot::Read { revision, .. } = observation.before else { unreachable!() };
            if let Some(reason) = trace.preexisting {
                self.close_sample(reason);
                return;
            }
            if snapshot_identity_changed(observation, open.identity)
                || !matches!(observation.after, EchoSnapshot::Read { present: true, .. })
                || trace.credit(open, started, ended, marker, (self.frames, revision)).is_none()
            {
                // When: the candidate cannot be bound to the projected row, neither trace may credit it.
                self.close_sample(UnattributedReason::RevisionChanged);
                return;
            }
        }
        self.attribute(observation, started, ended);
    }
}

/// Match the clock behind Instant: raw uptime on Darwin, CLOCK_MONOTONIC on Linux.
/// The Linux focus sampler also uses this clock for its independent observations.
#[cfg(unix)]
pub(super) fn monotonic_ns() -> Option<u64> {
    #[cfg(target_os = "macos")]
    let clock = libc::CLOCK_UPTIME_RAW;
    #[cfg(not(target_os = "macos"))]
    let clock = libc::CLOCK_MONOTONIC;
    let mut stamp = std::mem::MaybeUninit::<libc::timespec>::uninit();
    let result =
        // SAFETY: stamp points to writable timespec storage for the duration of clock_gettime.
        unsafe { libc::clock_gettime(clock, stamp.as_mut_ptr()) };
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

/// Widen before scaling: a machine-wide QPC tick count can overflow a u64 in the product.
#[cfg(any(windows, test))]
fn qpc_ns(ticks: i64, frequency: i64) -> Option<u64> {
    let nanos = u128::try_from(ticks).ok()? * 1_000_000_000;
    u64::try_from(nanos.checked_div(u128::try_from(frequency).ok()?)?).ok()
}

/// Both overlaid builds must use the same QPC domain as Instant without requiring a
/// Windows feature in either revision's manifest. Kernel32 returns BOOL and writes LARGE_INTEGER.
#[cfg(windows)]
fn monotonic_ns() -> Option<u64> {
    // SAFETY: Kernel32's two performance queries use the system ABI, one LARGE_INTEGER output and a BOOL result.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
        fn QueryPerformanceCounter(ticks: *mut i64) -> i32;
    }
    let (mut frequency, mut ticks) = (0, 0);
    let success =
        // SAFETY: Both output pointers refer to distinct, aligned i64 values live through the calls.
        unsafe { QueryPerformanceFrequency(&mut frequency) != 0 && QueryPerformanceCounter(&mut ticks) != 0 };
    if !success {
        return None;
    }
    qpc_ns(ticks, frequency)
}

fn matrix_origin() -> Result<(Instant, u64), String> {
    let stamp = monotonic_ns().ok_or("missing monotonic clock at matrix GO")?;
    Ok((Instant::now(), stamp))
}

fn lifetime_row(grid: &Grid) -> Option<u64> {
    grid.scrollback_evicted().checked_add(grid.cursor_absolute_row())
}

/// A completed full-S3 line is either two source bytes or one 128-byte fixture line.
/// The sentinel and trailing shell output cannot inflate the verified payload.
fn flood_bytes(rows: u64, cols: u16) -> Option<u64> {
    if cols == 0 {
        return None;
    }
    let lines = rows.min(2_000_000);
    let bulk = ((rows - lines) / 127_u64.div_ceil(u64::from(cols))).min(409_600);
    Some(lines * 2 + bulk * 128)
}

impl Probe {
    pub(super) fn append_matrix(&self, document: &mut Value) {
        if let Some(trace) = &self.matrix {
            let Value::Object(fields) = trace.document() else { unreachable!() };
            document.as_object_mut().expect("result object").extend(fields);
        }
    }

    /// Snapshot geometry while all native roles are still blocked on their GO markers.
    pub(super) fn matrix_prepare(&mut self) -> Result<(), String> {
        let Some(trace) = self.matrix.as_ref() else { return Ok(()) };
        let main = self.app.main().ok_or("matrix lost its window")?;
        let tab = main.tab_states.get(main.tabs.active_index()).ok_or("matrix lost its tab")?;
        let leaves = tab.tree.leaves();
        if self.role_panes.len() != self.plan.roles.len()
            || leaves.len() != self.role_panes.len()
            || tab.tree.zoomed_pane_id().is_some()
            || leaves.iter().any(|pane| !self.role_panes.contains(pane))
            || Some(tab.active_pane) != self.role_panes.get(trace.cell.foreground()).copied()
        {
            return Err("matrix role count or foreground changed".into());
        }
        let mut roles = Vec::with_capacity(self.role_panes.len());
        for (index, &pane) in self.role_panes.iter().enumerate() {
            let (cols, rows, origin) = self
                .read_role_grid(index, |grid| (grid.cols, grid.rows, lifetime_row(grid)))
                .ok_or("missing matrix grid at GO")?;
            if trace.cell.duplex() && index == trace.cell.foreground() && (cols < 12 || rows < 4) {
                return Err("matrix grid too small for duplex bands".into());
            }
            let loaded =
                matches!(self.plan.roles[index], Workload::Flood { .. } | Workload::SustainedFlood);
            let mut role = Role::new(index, pane, (cols, rows), loaded);
            role.origin_row = origin.ok_or("matrix GO row overflow")?;
            roles.push(role);
        }
        self.matrix.as_mut().unwrap().roles = roles;
        Ok(())
    }

    pub(super) fn matrix_start(&mut self) -> Result<(), String> {
        let Some(trace) = self.matrix.as_mut() else { return Ok(()) };
        #[cfg(any(target_os = "linux", all(test, unix)))]
        let (origin, go_ns) = match &self.linux {
            Some(linux) => linux.go_instant.zip(linux.go_ns).ok_or("missing Linux matrix GO")?,
            None => matrix_origin()?,
        };
        #[cfg(not(any(target_os = "linux", all(test, unix))))]
        let (origin, go_ns) = matrix_origin()?;
        trace.start(origin, go_ns, sample_cpu_time().ok_or("missing matrix CPU baseline")?);
        Ok(())
    }

    /// Observe only parsed advances. Missing a busy sample leaves the elapsed gap intact.
    pub(super) fn matrix_observe(&mut self, now: Instant, final_read: bool) -> Result<(), String> {
        let Some(trace) = self.matrix.as_mut() else { return Ok(()) };
        if trace.end_ns.is_some()
            || (!final_read
                && trace.last_look.is_some_and(|last| {
                    now.saturating_duration_since(last)
                        < Duration::from_millis(crate::contention::OBSERVE_EVERY_MS)
                }))
        {
            return Ok(());
        }
        trace.last_look = Some(now);
        let panes = self.app.main_panes().ok_or("matrix lost its window")?;
        let (origin, go_ns, _) = trace.origin.ok_or("no matrix GO")?;
        for role in &mut trace.roles {
            if !role.loaded && !final_read {
                continue;
            }
            let pane = panes.get(&role.pane).ok_or("matrix lost a pane")?;
            let Some(parser) = pane.parser.try_lock_for(crate::contention::OBSERVE_WAIT) else {
                if final_read {
                    return Err(format!("matrix role {} final grid unavailable", role.role));
                }
                continue;
            };
            let grid = parser.grid();
            if (role.cols, role.rows) != (grid.cols, grid.rows) {
                return Err(format!("matrix role {} changed grid", role.role));
            }
            if !role.loaded {
                continue;
            }
            let bytes = if trace.cell.duplex() && role.role == trace.cell.foreground() {
                workload::duplex::load_bytes(grid)
            } else {
                let rows = lifetime_row(grid)
                    .and_then(|row| row.checked_sub(role.origin_row))
                    .ok_or("matrix lifetime row regressed")?;
                if trace.cell.inputs() == 0 {
                    flood_bytes(rows, grid.cols)
                } else {
                    rows.checked_mul(2)
                }
            };
            drop(parser);
            if let Some(bytes) = bytes {
                let stamp = Instant::now()
                    .checked_duration_since(origin)
                    .and_then(crate::record::duration_ns)
                    .and_then(|elapsed| go_ns.checked_add(elapsed))
                    .ok_or("invalid matrix progress clock")?;
                role.observe(stamp, bytes)?;
            }
        }
        Ok(())
    }

    /// End at the workload boundary, before any trailing hold, checkpoint or session teardown.
    pub(super) fn matrix_finish(&mut self) -> Result<(), String> {
        self.matrix_observe(Instant::now(), true)?;
        let trace = self.matrix.as_mut().ok_or("missing matrix")?;
        let (_, start, _) = trace.origin.ok_or("missing matrix GO")?;
        // Cross-process ordering needs a direct end sample, independent of the pairing
        // between the GO timestamp and the Instant used to interpolate in-trial events.
        let cpu = sample_cpu_time().ok_or("missing matrix CPU")?;
        let peak = peak_rss_bytes().ok_or("missing matrix peak RSS")?;
        #[cfg(any(target_os = "linux", all(test, unix)))]
        let end = if let Some(linux) = self.linux.as_mut() {
            linux.finish_matrix(&self.scratch)?
        } else {
            monotonic_ns().ok_or("invalid matrix end")?
        };
        #[cfg(not(any(target_os = "linux", all(test, unix))))]
        let end = monotonic_ns().ok_or("invalid matrix end")?;
        trace.stop(end, cpu, peak)?;
        let panes = self.app.main_panes().ok_or("matrix lost its window")?;
        for role in &mut trace.roles {
            let alive =
                panes.get(&role.pane).and_then(|pane| pane.pty.as_ref()).is_some_and(|pty| {
                    !pty.exit_observed().is_exited()
                        && matches!(pty.child_exit_probe().has_exited(), Ok(false))
                });
            role.finish(start, end, alive)?;
        }
        Ok(())
    }
}

fn percentiles(values: &mut [u64]) -> Option<(u64, u64)> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let rank = |percent: usize| values[(percent * values.len()).div_ceil(100) - 1];
    Some((rank(95), rank(99)))
}

#[cfg(any(unix, test))]
fn rss_bytes(value: i64, kibibytes: bool) -> Option<u64> {
    let bytes = u64::try_from(value).ok()?.checked_mul(if kibibytes { 1024 } else { 1 })?;
    (bytes > 0).then_some(bytes)
}

#[cfg(unix)]
fn peak_rss_bytes() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    let result =
        // SAFETY: usage points to writable storage for the host's complete rusage.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if result != 0 {
        return None;
    }
    let usage =
        // SAFETY: getrusage succeeded and initialized usage. macOS reports bytes, Linux KiB.
        unsafe { usage.assume_init() };
    rss_bytes(usage.ru_maxrss, cfg!(target_os = "linux"))
}

#[cfg(windows)]
fn peak_rss_bytes() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = u32::try_from(std::mem::size_of_val(&counters)).ok()?;
    // SAFETY: GetCurrentProcess is borrowed; counters is writable for the complete size passed.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) }.ok()?;
    u64::try_from(counters.PeakWorkingSetSize).ok().filter(|bytes| *bytes > 0)
}

#[cfg(test)]
#[path = "probe_matrix_tests.rs"]
mod probe_matrix_tests;
