//! Compile the Windows pressure API boundary without opening a handle or claiming a listener.

use super::PressureMailbox;
use std::sync::Arc;
use windows::Win32::System::Memory::{
    CreateMemoryResourceNotification, LowMemoryResourceNotification,
};

pub(super) struct PressureSource;

impl PressureSource {
    /// Report the listener as unavailable; a handle without a cancellable wait cannot deliver events.
    pub(super) fn new(
        _mailbox: Arc<PressureMailbox>,
        _wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let _ = (CreateMemoryResourceNotification, LowMemoryResourceNotification);
        None
    }
}
