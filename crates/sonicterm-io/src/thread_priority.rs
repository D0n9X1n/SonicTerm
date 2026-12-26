//! Scheduling priority for the threads between a program and the screen.

/// Give the calling thread the main thread's scheduling class. A reply crosses the reader, parser
/// and writer threads, so on a busy Mac each hop would otherwise wait behind default-class work.
pub fn enter_interactive_thread() {
    #[cfg(target_os = "macos")]
    {
        let error =
            // SAFETY: `pthread_set_qos_class_self_np` changes only the calling thread's scheduling class.
            unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
        };
        if error != 0 {
            // The thread keeps its default class and still works.
            tracing::debug!(error, "thread keeps its default scheduling class");
        }
    }
}

#[cfg(test)]
#[path = "thread_priority_tests.rs"]
mod thread_priority_tests;
