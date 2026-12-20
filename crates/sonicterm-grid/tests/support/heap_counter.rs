//! Same-thread allocation events, signed live bytes and high-water mark for grid consumers.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell as CountCell;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// Allocation events on this thread: every `alloc` and every `realloc`.
    ///
    /// Per thread, because the harness's own threads (result reporting, a finished test's
    /// teardown) allocate while a test measures, and the `MEASURE` lock cannot serialize them.
    /// A const-initialized `Cell` has no destructor, so reaching it never allocates or re-enters.
    static ALLOC_EVENTS: CountCell<usize> = const { CountCell::new(0) };
    // Exact signed deltas for fixtures that allocate and free entirely on this thread.
    pub(super) static LOCAL_BYTES: CountCell<isize> = const { CountCell::new(0) };
}

/// Count one allocation event on the calling thread; a thread already tearing down its locals is skipped.
fn note_alloc_event() {
    note_peak();
    let _ = ALLOC_EVENTS.try_with(|events| events.set(events.get() + 1));
}

struct Counting;

// SAFETY: Operations forward exact pointers, layouts, and sizes to `System`; atomic and const thread-local counts allocate nothing and cannot re-enter.
unsafe impl GlobalAlloc for Counting {
    // SAFETY: `layout` must be valid; the byte and event counts are allocation-free before forwarding it unchanged.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        let _ = LOCAL_BYTES.try_with(|bytes| bytes.set(bytes.get() + layout.size() as isize));
        note_alloc_event();
        // SAFETY: `layout` is the exact valid layout received under `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }
    // SAFETY: `ptr` and its original `layout` must match; allocation-free bookkeeping cannot re-enter deallocation.
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        let _ = LOCAL_BYTES.try_with(|bytes| bytes.set(bytes.get() - layout.size() as isize));
        // SAFETY: `ptr` and original `layout` are forwarded unchanged from the valid deallocation call.
        unsafe { System.dealloc(ptr, layout) }
    }
    // SAFETY: `ptr`, original `layout`, and `new_size` must be valid; the byte and event counts allocate nothing and cannot re-enter.
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE_BYTES.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        LIVE_BYTES.fetch_sub(layout.size().saturating_sub(new_size), Ordering::Relaxed);
        let _ = LOCAL_BYTES.try_with(|bytes| {
            bytes.set(bytes.get() + new_size as isize - layout.size() as isize);
        });
        note_alloc_event();
        // SAFETY: `ptr`, original `layout`, and `new_size` are forwarded unchanged under `GlobalAlloc::realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

thread_local! {
    pub(super) static PEAK: CountCell<isize> = const { CountCell::new(0) };
}

/// Called after the allocator records the new net balance for alloc or realloc. A
/// shrink cannot raise the peak. Neither TLS accessor allocates or runs destructors.
fn note_peak() {
    let _ = LOCAL_BYTES.try_with(|bytes| {
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(bytes.get())));
    });
}

pub(super) fn live() -> isize {
    LOCAL_BYTES.with(CountCell::get)
}

/// Allocation events the calling thread has made so far.
pub(super) fn alloc_events() -> usize {
    ALLOC_EVENTS.with(CountCell::get)
}
