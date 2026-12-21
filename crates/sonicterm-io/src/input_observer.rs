//! Optional observer shared by the sender clones of one writer queue.

use parking_lot::Mutex;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

type Callback = Arc<dyn Fn(&[u8]) + Send + Sync>;

#[derive(Default)]
pub(crate) struct Observer {
    enabled: AtomicBool,
    callback: Mutex<Option<Callback>>,
}

impl std::fmt::Debug for Observer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Observer(..)")
    }
}

impl Observer {
    // Ordering: enabled Release publishes the installed callback to the Acquire fast path.
    pub(crate) fn install(&self, callback: Callback) {
        *self.callback.lock() = Some(callback);
        self.enabled.store(true, Ordering::Release);
    }

    // Ordering: enabled Acquire skips the mutex for writers without a registered callback.
    pub(crate) fn current(&self) -> Option<Callback> {
        self.enabled.load(Ordering::Acquire).then(|| self.callback.lock().clone()).flatten()
    }
}

/// Removing this subscription disconnects both queues without retaining their writer or PTY.
#[must_use]
pub struct InputSubscription {
    slots: [Arc<Observer>; 2],
    callback: Callback,
}

impl InputSubscription {
    pub(crate) fn new(slots: [Arc<Observer>; 2], callback: Callback) -> Self {
        for slot in &slots {
            slot.install(callback.clone());
        }
        Self { slots, callback }
    }
}

// Lifecycle: InputSubscription releases each slot only while its callback still matches.
impl Drop for InputSubscription {
    // Ordering: enabled Release disables future probes; the callback mutex serializes replacement.
    fn drop(&mut self) {
        for slot in &self.slots {
            let mut current = slot.callback.lock();
            if current.as_ref().is_some_and(|active| Arc::ptr_eq(active, &self.callback)) {
                *current = None;
                slot.enabled.store(false, Ordering::Release);
            }
        }
    }
}
