//! Opt-in Rust allocation inventory on the Metal window thread. The native allocator,
//! other threads and GPU residency are outside this counter; this is not a timing probe.

use super::*;
use sonicterm_gpu::core::SkipReason;
use sonicterm_ui::selection::Selection;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell as Local, RefCell};
use std::collections::BTreeMap;
use std::ffi::CStr;

const DEPTH: usize = 48;
const LIMIT: usize = 8192;

struct Request {
    bytes: usize,
    stack: [usize; DEPTH],
}

thread_local! {
    static ARMED: Local<bool> = const { Local::new(false) };
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    static LOST: Local<bool> = const { Local::new(false) };
}

// Never grow, symbolize, log or panic in the allocator. Fail the sample outside it
// if recording re-enters, fills the reserved slots or cannot collect a stack.
fn record(bytes: usize) {
    if !ARMED.try_with(Local::get).unwrap_or(false) {
        return;
    }
    let _ = REQUESTS.try_with(|requests| {
        let Ok(mut requests) = requests.try_borrow_mut() else {
            LOST.set(true);
            return;
        };
        if requests.len() == requests.capacity() {
            LOST.set(true);
            return;
        }
        let mut stack = [0usize; DEPTH];
        let depth =
            // SAFETY: stack has DEPTH writable pointer-sized slots; backtrace writes at most DEPTH.
            unsafe { libc::backtrace(stack.as_mut_ptr().cast(), DEPTH as libc::c_int) };
        if depth <= 0 {
            LOST.set(true);
        }
        requests.push(Request { bytes, stack });
    });
}

struct Inventory;

// SAFETY: Inventory forwards every allocation to System, preserving the original layout and pointer.
unsafe impl GlobalAlloc for Inventory {
    // SAFETY: the caller supplies a valid nonzero allocation layout.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        // SAFETY: forward the caller's unmodified layout to System.
        unsafe { System.alloc(layout) }
    }

    // SAFETY: the caller supplies a valid layout for zero-filled storage.
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        // SAFETY: preserve both the layout and zero initialization.
        unsafe { System.alloc_zeroed(layout) }
    }

    // SAFETY: block is a live allocation from System with this layout.
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        // SAFETY: return the original block and layout to its allocator.
        unsafe { System.dealloc(block, layout) }
    }

    // SAFETY: the caller supplies a live block and valid replacement size.
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record(size);
        // SAFETY: System receives the same block, layout and replacement size.
        unsafe { System.realloc(block, layout, size) }
    }
}

#[global_allocator]
static INVENTORY: Inventory = Inventory;

struct Scope;

// Lifecycle: Scope disarms ARMED before reporting, even if drawing exits early.
impl Drop for Scope {
    fn drop(&mut self) {
        ARMED.set(false);
    }
}

// Resolve only after disarming. Prefer the allocating subsystem over Vec/Arc internals
// and the calling App. Image and symbol-relative offsets survive address randomization.
fn owner(stack: &[usize; DEPTH]) -> String {
    let mut fallback = None;
    for &address in stack.iter().take_while(|address| **address != 0) {
        let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
        let found =
            // SAFETY: dladdr inspects a sampled return address and writes one Dl_info on success.
            unsafe { libc::dladdr(address as *const _, info.as_mut_ptr()) };
        if found == 0 {
            continue;
        }
        let info =
            // SAFETY: successful dladdr initialized the output. A missing symbol is a null pointer.
            unsafe { info.assume_init() };
        if info.dli_fname.is_null() || info.dli_sname.is_null() || info.dli_saddr.is_null() {
            continue;
        }
        let name =
            // SAFETY: dyld owns the NUL-terminated name in a loaded image; inspect it immediately.
            unsafe { CStr::from_ptr(info.dli_sname) }.to_string_lossy();
        if name.contains("allocations") || name.contains("__rust_") {
            continue;
        }
        let Some(offset) = address.checked_sub(info.dli_saddr as usize) else { continue };
        let image =
            // SAFETY: successful dladdr supplied a non-null, NUL-terminated image name.
            unsafe { CStr::from_ptr(info.dli_fname) }.to_string_lossy();
        // Keep the image basename, not the local build path, in allocation logs.
        let image = image.rsplit('/').next().unwrap_or_default();
        let site = || format!("{image} {name}+{offset:#x}");
        if name.contains("sonicterm_")
            || name.contains("wgpu")
            || name.contains("winit")
            || name.contains("naga")
            || name.contains("metal")
            || name.contains("objc2")
            || name.contains("tracing_")
            || name.contains("parking_lot")
            || name.contains("arc_swap")
        {
            return site();
        }
        if fallback.is_none() && !name.contains("GlobalAlloc") {
            fallback = Some(site());
        }
    }
    fallback.unwrap_or_else(|| "unresolved".to_owned())
}

// Each row is one allocation site, not a peak. Reallocation counts its full new request.
fn measured<T>(role: &str, workload: &str, phase: &str, run: impl FnOnce() -> T) -> Result<T> {
    REQUESTS.with_borrow_mut(Vec::clear);
    LOST.set(false);
    ARMED.set(true);
    let scope = Scope;
    let result = run();
    drop(scope);
    ensure!(!LOST.get(), "incomplete allocation inventory: {role} {workload} {phase}");
    REQUESTS.with_borrow(|requests| {
        let mut sites = BTreeMap::new();
        let mut symbols = BTreeMap::new();
        for request in requests {
            let site = symbols.entry(request.stack).or_insert_with(|| owner(&request.stack));
            let totals = sites.entry(site.clone()).or_insert((0usize, 0usize));
            totals.0 += 1;
            totals.1 += request.bytes;
        }
        let bytes: usize = requests.iter().map(|request| request.bytes).sum();
        println!("ALLOC {role} {workload} {phase} total {} {bytes}", requests.len());
        for (site, (calls, bytes)) in sites {
            println!("ALLOC {role} {workload} {phase} site {calls} {bytes} {site}");
        }
    });
    Ok(result)
}

impl Case {
    // One tab, two visible panes, fixed surface and font, no shell or real input. Warm
    // both edit glyphs, row caches, layout, selection and split sizes before sampling.
    pub(super) fn frame_allocations(&mut self, deadline: Instant) -> Result<()> {
        let role =
            if self.app.__test_main_window_id() == Some(self.owner) { "main" } else { "child" };
        REQUESTS.with_borrow_mut(|requests| {
            requests.clear();
            requests.reserve_exact(LIMIT);
        });
        let control =
            measured(role, "control", "positive", || std::hint::black_box(vec![0u8; 137]))?;
        ensure!(
            REQUESTS
                .with_borrow(|requests| requests.len() == 1 && requests[0].bytes == control.len()),
            "bad allocator control"
        );
        let mut posts = Vec::with_capacity(self.panes.len());
        for pane in self.panes {
            self.app.__test_service_local_receipt(pane);
            ensure!(!publication(&self.app, self.owner, pane)?.pending, "dispatch still pending");
        }
        let active = self.panes[1];
        // Remove the pixel fixture before warmup. Keep the native window and its warmed renderer.
        ensure!(
            self.app.__test_set_pane_inline_images(self.owner, active, Vec::new()),
            "missing media owner"
        );
        for pass in 0..3 {
            for workload in
                ["edit", "idle", "overlay", "clear", "resize", "restore", "idle-restored"]
            {
                ensure!(Instant::now() < deadline, "inventory deadline");
                let owner = self.owner;
                let prior_size =
                    self.app.__test_child_pane_grid_size(owner, active).context("grid")?;
                let change = || -> Result<()> {
                    match workload {
                        "edit" => {
                            let edit =
                                if pass % 2 == 0 { b"\x1b[5;3HWWWW" } else { b"\x1b[5;3HMMMM" };
                            self.app.__test_publish_pane_output(owner, active, edit);
                        }
                        "resize" | "restore" => {
                            let direction = if workload == "resize" {
                                Direction::Left
                            } else {
                                Direction::Right
                            };
                            ensure!(
                                self.app
                                    .__test_invoke_resize_active_split_in_child(owner, direction),
                                "resize route"
                            );
                        }
                        "overlay" | "clear" => {
                            let mut selection = Selection::new(u64::from(EDIT_ROW), 2);
                            selection.extend(u64::from(EDIT_ROW), 5);
                            ensure!(
                                self.app.__test_set_child_selection(
                                    owner,
                                    (workload == "overlay").then_some(selection)
                                ),
                                "selection"
                            );
                        }
                        _ => return Ok(()),
                    }
                    self.app.__test_install_local_views(owner)
                };
                let sample = pass == 2;
                if sample {
                    measured(role, workload, "prepare", change)??;
                } else {
                    let mut change = change;
                    change()?;
                }
                if matches!(workload, "resize" | "restore") {
                    ensure!(
                        self.app
                            .__test_child_pane_grid_size(owner, active)
                            .context("resized grid")?
                            != prior_size,
                        "split did not resize"
                    );
                }
                ensure!(
                    self.app.__test_set_window_last_render(
                        owner,
                        Instant::now() - Duration::from_secs(1)
                    ),
                    "pacing owner"
                );
                let renderer = self.app.__test_window_renderer_mut(owner).context("renderer")?;
                let before = renderer.frame_stats();
                let misses = renderer.__test_glyph_atlas_misses();
                let mut draw = || self.app.__test_draw_projected(owner, &mut posts);
                let outcome =
                    if sample { measured(role, workload, "draw", draw)?? } else { draw()? };
                let idle = workload.starts_with("idle");
                if idle {
                    ensure!(
                        matches!(
                            outcome,
                            PresentOutcome::Skipped(SkipReason::Unchanged | SkipReason::Noop)
                        ),
                        "idle {outcome:?}"
                    );
                } else {
                    ensure!(matches!(outcome, PresentOutcome::Presented), "{workload} {outcome:?}");
                }
                let renderer = self.app.__test_window_renderer_mut(owner).context("renderer")?;
                let after = renderer.frame_stats();
                if sample {
                    println!(
                        "CACHE {role} {workload} hits={} misses={} atlas_misses={}",
                        after.row_cache_hits - before.row_cache_hits,
                        after.row_cache_misses - before.row_cache_misses,
                        renderer.__test_glyph_atlas_misses() - misses
                    );
                }
                let mut settle = || -> Result<()> {
                    for (pane, ticket) in posts.drain(..) {
                        self.app.__test_retire_local_clearance(owner, pane, ticket)?;
                    }
                    Ok(())
                };
                if sample {
                    measured(role, workload, "retire", settle)??;
                } else {
                    settle()?;
                }
                let current = publication(&self.app, owner, active)?;
                ensure!(
                    !current.pending
                        && current.installed == current.observed
                        && current.installed == current.live,
                    "{workload} unsettled {current:?}"
                );
                ensure!(
                    self.app.__test_window_selection(owner).context("selection owner")?.is_some()
                        == (workload == "overlay"),
                    "{workload} wrong selection"
                );
                if workload == "edit" {
                    let parser =
                        self.app.frontmost().context("owner")?.panes[&active].parser.lock();
                    ensure!(
                        parser.grid().row(EDIT_ROW)[2].ch == if pass % 2 == 0 { 'W' } else { 'M' },
                        "wrong edit"
                    );
                }
            }
        }
        REQUESTS.with_borrow_mut(|requests| *requests = Vec::new());
        Ok(())
    }
}
