//! The App's test-only seams in one owner: clipboard overrides, the PTY write ledger and its gate,
//! the viewport override, and the observations unit tests read. Each field keeps its own cfg gate,
//! so a release build carries only those production code or the perf harness reads.

use std::sync::Arc;

use parking_lot::Mutex;

#[cfg(test)]
use super::{pane_launch, retention, PtyInputSource, WindowId};

/// Test-only App state, grouped so the `test-support` audit can see it in one place.
#[derive(Default)]
#[doc(hidden)]
pub struct TestSupportState {
    /// Native resize inputs for a headless window: owner, fullscreen, maximized and maximum texture axis.
    #[cfg(test)]
    pub(in crate::app) mcp_native_size: Option<(WindowId, bool, bool, u32)>,
    /// Every theme a reload handed a window, with its opacity: a headless window has no renderer to ask.
    #[cfg(test)]
    pub(in crate::app) theme_deliveries: Vec<(WindowId, String, f32)>,
    /// Collect resolved clicks instead of invoking any host opener in pointer tests.
    #[cfg(test)]
    pub(in crate::app) mcp_activation_attempts: Option<Vec<u64>>,
    /// Test-only in-memory clipboard override for integration tests that need
    /// to observe copy/paste routing without depending on a desktop clipboard
    /// service. `None` means production arboard behavior; `Some(_)` means reads
    /// and writes use this buffer instead.
    #[doc(hidden)]
    pub(in crate::app) test_clipboard_text: Option<String>,
    /// Test-only copied-file list standing in for the native clipboard's file
    /// list. Installing either test override keeps every read off the desktop
    /// clipboard; `None` here then means no files are on the clipboard.
    #[doc(hidden)]
    pub(in crate::app) test_clipboard_files: Option<Vec<std::path::PathBuf>>,
    /// What each pane runs, by name, instead of asking the system; a pane it leaves out is idle.
    #[cfg(test)]
    pub(in crate::app) test_running_programs: Option<std::collections::HashMap<u64, String>>,
    /// Stand-in for a Linux desktop's primary selection: present on any host, a test sees what
    /// selecting wrote and what the middle button pastes.
    #[cfg(test)]
    pub(in crate::app) test_primary_text: Option<String>,
    /// Test-only clipboard write rejection injected at the production write
    /// boundary. Disabled in every constructor so ordinary runs retain the real
    /// clipboard behavior and the in-memory success seam remains opt-in.
    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::app) test_clipboard_write_failure: bool,
    /// Test-only PTY write ledger. `write_to_pane` records every boundary write
    /// here before resolving the pane to a real PTY, so headless tests can assert
    /// which pane an action targeted without constructing a process-backed PTY.
    #[doc(hidden)]
    pub(in crate::app) test_pty_writes: Arc<Mutex<Vec<(u64, Vec<u8>)>>>,
    /// Unit-test observation of actual PTY spawn inputs; absent from production builds.
    #[cfg(test)]
    pub(in crate::app) test_pane_launches: std::cell::RefCell<Vec<(u64, pane_launch::PaneLaunch)>>,
    /// Unit-test record of each window a report redirect asked the platform to focus.
    #[cfg(test)]
    pub(in crate::app) test_focus_requests: std::cell::RefCell<Vec<WindowId>>,
    /// Unit-test record of each logged PTY write's pane and producer source, so tests can check attribution.
    #[cfg(test)]
    pub(in crate::app) test_pty_write_sources: std::cell::RefCell<Vec<(u64, PtyInputSource)>>,
    /// Whether the PTY write ledger above is actually recorded. `false` in
    /// production so `write_to_pane` does no lock/clone/push per
    /// write (the ledger would otherwise grow unbounded for the whole
    /// session —). Set `true` when the app is built without an
    /// event-loop proxy (headless/test construction) so existing tests keep
    /// capturing writes with no per-test opt-in.
    #[doc(hidden)]
    pub(in crate::app) pty_write_log_enabled: bool,
    /// Unit-test observation of every scheduler trim decision, in pass order.
    #[cfg(test)]
    pub(in crate::app) test_scheduler_trims: Vec<(WindowId, retention::TrimDecision)>,
    /// Opt-in record of idle trim selections, including headless windows without a renderer.
    #[cfg(test)]
    pub(in crate::app) test_idle_trim_due: Option<Vec<WindowId>>,
    /// Test-only viewport override. When
    /// `Some((outer, cell_w, cell_h))`, [`App::compute_active_pane_rects`]
    /// uses `outer` instead of fetching the renderer's logical size and
    /// [`App::resize_visible_panes`] uses `(cell_w, cell_h)` instead of
    /// the renderer's `cell_size()`. Lets tests exercise the production
    /// `close_active_pane` path (Grid + PtyHandle resize wiring) without
    /// a live wgpu surface. Stays `None` in release builds whose tests
    /// don't touch it.
    #[doc(hidden)]
    pub test_viewport_override: Option<(sonicterm_ui::pane::Rect, f32, f32)>,
}
