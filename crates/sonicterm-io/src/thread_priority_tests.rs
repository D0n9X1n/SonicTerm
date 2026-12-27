//! The threads between a program and the screen run in the main thread's scheduling class.

/// The class belongs to the thread that asked for it: a thread that did not keeps its own.
#[cfg(target_os = "macos")]
#[test]
fn the_calling_thread_becomes_interactive() {
    fn class() -> u32 {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut priority = 0;
        let error =
            // SAFETY: both pointers name live locals of the types `pthread_get_qos_class_np` writes.
            unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority)
        };
        assert_eq!(error, 0);
        class as u32
    }
    let interactive = libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE as u32;
    let raised = std::thread::spawn(|| {
        super::enter_interactive_thread();
        class()
    });
    assert_eq!(raised.join().unwrap(), interactive);
    assert_ne!(std::thread::spawn(class).join().unwrap(), interactive);
}
