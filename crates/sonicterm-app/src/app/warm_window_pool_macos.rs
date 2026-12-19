//! One libdispatch memory-pressure source per session. Dispatch owns the callback context.

use super::PressureMailbox;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::sync::Arc;

// SAFETY: These libSystem signatures follow dispatch/source.h and dispatch/object.h. The
// source type is an opaque exported object; only its address is used.
unsafe extern "C" {
    static _dispatch_source_type_memorypressure: u8;
    fn dispatch_source_create(
        kind: *const u8,
        handle: usize,
        mask: usize,
        queue: *mut c_void,
    ) -> *mut c_void;
    fn dispatch_set_context(source: *mut c_void, context: *mut c_void);
    fn dispatch_set_finalizer_f(source: *mut c_void, finalizer: extern "C" fn(*mut c_void));
    fn dispatch_source_set_event_handler_f(
        source: *mut c_void,
        handler: extern "C" fn(*mut c_void),
    );
    fn dispatch_activate(source: *mut c_void);
    fn dispatch_source_get_data(source: *mut c_void) -> usize;
    fn dispatch_source_cancel(source: *mut c_void);
    fn dispatch_release(source: *mut c_void);
}

struct Context {
    // Borrowed only while dispatch is running the handler. Retaining it would cycle the source.
    source: NonNull<c_void>,
    mailbox: Arc<PressureMailbox>,
    wake: Box<dyn Fn() + Send + Sync>,
}

extern "C" fn pressure(context: *mut c_void) {
    let context =
        // SAFETY: Dispatch keeps the boxed Context alive through this handler, even during cancellation.
        unsafe { &*context.cast::<Context>() };
    let mask =
        // SAFETY: dispatch_source_get_data reads the live source only from its own event handler.
        unsafe { dispatch_source_get_data(context.source.as_ptr()) };
    // A failed wake leaves the batch for ordinary maintenance. Never unwind into libdispatch.
    let _ = catch_unwind(AssertUnwindSafe(|| context.mailbox.deliver(mask, &*context.wake)));
}

extern "C" fn finalize(context: *mut c_void) {
    let context =
        // SAFETY: Dispatch calls finalize once after all handlers finish. Only it takes the Box::into_raw context back.
        unsafe { Box::from_raw(context.cast::<Context>()) };
    // The captured wake's destructor also runs across a C callback boundary.
    let _ = catch_unwind(AssertUnwindSafe(|| drop(context)));
}

pub(super) struct PressureSource(NonNull<c_void>);

impl PressureSource {
    /// Request normal, warning and critical events on dispatch's default global queue.
    pub(super) fn new(
        mailbox: Arc<PressureMailbox>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let source = NonNull::new(
            // SAFETY: DISPATCH_SOURCE_TYPE_MEMORYPRESSURE uses a zero handle, the three pressure
            // bits and a null default queue. A null result transfers no ownership.
            unsafe {
                dispatch_source_create(
                    &raw const _dispatch_source_type_memorypressure,
                    0,
                    0x07,
                    std::ptr::null_mut(),
                )
            },
        )?;
        let context = Box::new(Context { source, mailbox, wake: Box::new(wake) });
        // SAFETY: The source is inactive and uniquely owned. Bind the context before the handler,
        // transfer reclamation to its finalizer, then activate exactly once.
        unsafe {
            dispatch_set_context(source.as_ptr(), Box::into_raw(context).cast());
            dispatch_set_finalizer_f(source.as_ptr(), finalize);
            dispatch_source_set_event_handler_f(source.as_ptr(), pressure);
            dispatch_activate(source.as_ptr());
        }
        Some(Self(source))
    }
}

// Lifecycle: PressureSource pairs dispatch_source_cancel with dispatch_release of its creation reference.
impl Drop for PressureSource {
    fn drop(&mut self) {
        // SAFETY: This is the sole owner of the activated source. Dispatch holds any in-flight
        // handler alive and finalizes its context after the last reference is released.
        unsafe {
            dispatch_source_cancel(self.0.as_ptr());
            dispatch_release(self.0.as_ptr());
        }
    }
}
