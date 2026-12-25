//! Does an erase allocate for a log line nobody reads?
//!
//! Progress bars and prompts send EL on every update, and full-screen programs send ED on every
//! repaint, so a description built before the log level is checked is paid for on each of them.
//! Measured with a counting allocator, which lives in an integration test because
//! `#[global_allocator]` is crate-wide. The count is per thread, so the test harness's own
//! allocations on other threads are not seen.

#![warn(clippy::min_ident_chars)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use sonicterm_grid::grid::Grid;
use sonicterm_vt::vt::Parser;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: Operations forward exact pointers, layouts, and sizes to `System`; counting in a const-initialized thread-local allocates nothing.
unsafe impl GlobalAlloc for Counting {
    // SAFETY: `layout` must be valid; the count changes before `layout` is forwarded unchanged.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // A thread tearing down its locals still allocates; those are not this test's.
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        // SAFETY: `layout` is the exact valid layout received under `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }
    // SAFETY: `ptr` and its original `layout` must match and are forwarded unchanged.
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and original `layout` are forwarded unchanged from the valid deallocation call.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// With the `sonicterm_vt::erase` log off, erasing a warm screen allocates nothing in any mode.
#[test]
fn an_erase_allocates_nothing_while_its_log_is_off() {
    let mut parser = Parser::new(Grid::new(80, 24));
    let erases = b"\r\x1b[K\x1b[1K\x1b[2K\x1b[J\x1b[1J\x1b[2J\x1b[3J";
    parser.advance(erases);
    let before = ALLOCATIONS.get();
    for _ in 0..1_000 {
        parser.advance(erases);
    }
    assert_eq!(ALLOCATIONS.get() - before, 0);
}
