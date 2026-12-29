//! sonicterm-io — PTY + process probes for SonicTerm Terminal.

#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(clippy::min_ident_chars)]

pub mod command_resolve;
#[cfg(feature = "test-support")]
pub mod conpty_fixture;
#[cfg(windows)]
mod conpty_runtime;
#[cfg(any(target_os = "macos", test))]
mod fg_select;
#[cfg(windows)]
pub mod foreground_proc;
pub mod proc_info;
// The PTY backend and its tests keep their current identifier names.
mod input_observer;
#[allow(clippy::min_ident_chars)]
pub mod pty;
pub mod pty_backend_feasibility;
mod reply_spill_pool;
mod reply_spool;
pub mod terminal_holder;
mod thread_priority;
/// Terminal input that several panes can share without a copy.
pub use bytes::Bytes;
pub use input_observer::InputSubscription;
pub use thread_priority::enter_interactive_thread;

pub use reply_spill_pool::{SpillPool, PROCESS_SPILL_BUDGET_BYTES};
pub use reply_spool::{
    is_budget_refusal, PtyReplySender, ReplyBudgetExceeded, ReplySpoolStats, SPILL_BUDGET_BYTES,
};
#[cfg(feature = "test-support")]
pub use reply_spool::{reply_spool_for_test, ReplyDrain};

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
