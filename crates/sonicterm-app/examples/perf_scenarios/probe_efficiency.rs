//! Optional process observations. Missing evidence drops a diagnostic, never the measured run.

use super::*;
use serde::Serialize;
use sonicterm_logging::process_report::sample_cpu_time;

#[cfg(target_os = "macos")]
fn footprint() -> Option<u64> {
    sonicterm_logging::process_report::sample_footprint().current.bytes().filter(|bytes| *bytes > 0)
}

#[cfg(not(target_os = "macos"))]
fn footprint() -> Option<u64> {
    // RSS and private commit cannot stand in for physical footprint.
    None
}

#[derive(Default)]
pub(super) struct Footprints {
    largest: Option<u64>,
    missed: bool,
}

impl Footprints {
    pub(super) fn observe(&mut self, sample: Option<u64>) {
        self.missed |= sample.is_none_or(|bytes| bytes == 0);
        self.largest = self.largest.max(sample);
    }

    pub(super) fn peak(&self) -> Option<u64> {
        self.largest.filter(|_| !self.missed)
    }
}

pub(super) fn cpu_delta_ns(start: Option<Duration>, end: Option<Duration>) -> Option<u64> {
    crate::record::duration_ns(end?.checked_sub(start?)?).filter(|delta| *delta > 0)
}

/// Count source payload, not terminal CR expansion, echoes, READY or the sentinel. A finite
/// producer must reach its exact sentinel row even if its concurrent input phase ends first.
pub(super) fn delivered_bytes(workload: Workload, rows: u64, cols: u16) -> Option<u64> {
    if cols == 0 || rows == 0 {
        return None;
    }
    match workload {
        Workload::SustainedFlood => rows.checked_mul(2),
        Workload::Flood { lines, bulk_bytes } => {
            let lines = u64::from(lines);
            let bulk_rows = (bulk_bytes / 128).checked_mul(127_u64.div_ceil(u64::from(cols)))?;
            if !bulk_bytes.is_multiple_of(128) || lines.checked_add(bulk_rows)? != rows {
                return None;
            }
            (2 * lines).checked_add(bulk_bytes)
        }
        _ => None,
    }
}

#[derive(Serialize)]
pub(super) struct Efficiency {
    pid: u32,
    start_us: Option<u64>,
    panes: Vec<u64>,
    phase: &'static str,
    cpu_ns: Option<u64>,
    load_bytes: Option<u64>,
    pre_bytes: Option<u64>,
    peak_bytes: Option<u64>,
    end_bytes: Option<u64>,
    idle_bytes: Option<u64>,
    idle_ns: Option<u64>,
    #[serde(skip)]
    baseline: Option<Duration>,
    #[serde(skip)]
    samples: Footprints,
    #[serde(skip)]
    next_sample: Option<Instant>,
}

impl Probe {
    pub(super) fn efficiency_owners_match(&self, panes: &[u64]) -> bool {
        let Some(current) = self.app.main_panes() else { return false };
        panes == self.role_panes
            && panes.len() == self.plan.roles.len()
            && panes.len() == current.len()
            && panes
                .iter()
                .enumerate()
                .all(|(index, pane)| current.contains_key(pane) && !panes[..index].contains(pane))
    }

    /// Capture the process before the first GO write. Matrix CPU and delivered bytes already
    /// have their own interval; only quiet end footprints and the finite S3 settle are needed there.
    pub(super) fn begin_efficiency(&mut self) {
        let phase = match (self.plan.scenario, self.plan.variant) {
            ("S3", _) => "flood",
            ("S2", "flood") | ("S13", _) => "typing",
            ("S6", "flood") => "sweep",
            _ => return,
        };
        if self.matrix.is_some()
            && (!cfg!(target_os = "macos")
                || (phase != "flood"
                    && self.plan.roles.iter().any(|role| *role != Workload::IdleShell)))
        {
            return;
        }
        if !self.efficiency_owners_match(&self.role_panes) {
            return;
        }
        let pid = std::process::id();
        #[cfg(target_os = "macos")]
        let start_us = sonicterm_io::proc_info::process_start_token(pid);
        #[cfg(not(target_os = "macos"))]
        let start_us = None;
        let samples = Footprints::default();
        let recovery = cfg!(target_os = "macos") && phase == "flood";
        let pre_bytes = recovery.then(footprint).flatten();
        self.efficiency = Some(Efficiency {
            pid,
            start_us,
            panes: self.role_panes.clone(),
            phase,
            cpu_ns: None,
            load_bytes: None,
            pre_bytes,
            peak_bytes: None,
            end_bytes: None,
            idle_bytes: None,
            idle_ns: None,
            samples,
            next_sample: recovery.then(|| Instant::now() + SCAN_INTERVAL),
            baseline: self.matrix.is_none().then(sample_cpu_time).flatten(),
        });
    }

    /// Sample only on existing turns. Do not add a wake, thread, or hold to a timed run.
    pub(super) fn observe_efficiency(&mut self) {
        let Some(trace) = self.efficiency.as_mut() else { return };
        let Some(next) = trace.next_sample else { return };
        let now = Instant::now();
        if now >= next {
            trace.samples.observe(footprint());
            trace.next_sample = Some(now + SCAN_INTERVAL);
        }
    }

    fn parsed_load(&self) -> Option<u64> {
        let workload = *self.plan.roles.first()?;
        let origin = self.ready_rows.first().copied().flatten()?.checked_add(1)?;
        let pane = self.role_pane(0)?;
        let parser = pane.parser.try_lock_for(crate::contention::OBSERVE_WAIT)?;
        let grid = parser.grid();
        let end = match workload {
            Workload::SustainedFlood => {
                grid.scrollback_evicted().checked_add(grid.cursor_absolute_row())?
            }
            Workload::Flood { .. } => {
                sentinel_row(grid, self.sentinels.first()?, workload, scenarios::BUILD_HOST)?
            }
            _ => return None,
        };
        delivered_bytes(workload, end.checked_sub(origin)?, grid.cols)
    }

    /// Close the byte and CPU interval together. Idle is sampled separately, before the end
    /// checkpoint and session teardown. A sustained writer never enters a recovery interval.
    pub(super) fn finish_efficiency(&mut self, phase: &'static str, elapsed: Duration) {
        let Some(trace) = self.efficiency.as_ref() else { return };
        let idle = phase == "idle" && trace.phase == "flood";
        if phase != trace.phase && !idle {
            return;
        }
        if !self.efficiency_owners_match(&trace.panes) {
            self.efficiency = None;
            return;
        }
        let load = (!idle && self.matrix.is_none()).then(|| self.parsed_load()).flatten();
        let trace = self.efficiency.as_mut().unwrap();
        if idle {
            trace.idle_ns = crate::record::duration_ns(elapsed);
            trace.idle_bytes = footprint();
            return;
        }
        trace.load_bytes = load;
        trace.cpu_ns =
            trace.baseline.and_then(|start| cpu_delta_ns(Some(start), sample_cpu_time()));
        trace.end_bytes = footprint();
        if trace.next_sample.take().is_some() {
            trace.samples.observe(trace.end_bytes);
            trace.peak_bytes = trace.samples.peak();
        }
    }
}
