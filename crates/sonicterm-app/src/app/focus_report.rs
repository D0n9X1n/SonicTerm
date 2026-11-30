//! DECSET 1004 focus reports follow the pane that holds keyboard focus: the active pane of the
//! active tab in the window the platform last reported focused. Each settle compares that pane
//! with the one last told it gained focus and reports the change, the loss first.
//!
//! Keyboard focus is recorded only from native focus events, never from the windows SonicTerm
//! routes commands to, so a window that was asked to come forward but never took focus moves no
//! report. A pane that keeps focus while its tab moves to another window reports nothing.

use winit::window::WindowId;

use super::input_dispatch::PtyInputSource;
use super::App;

/// The focus DECSET 1004 reports describe.
#[derive(Debug, Default)]
pub(crate) struct FocusReportState {
    /// The window the platform last reported focused; `None` after its blur.
    keyboard_window: Option<WindowId>,
    /// The pane last told it gained focus, until it is told it lost it.
    holder: Option<u64>,
    /// A jump into another window that changed nothing there and only asked the platform to
    /// focus it: said once that window's native focus confirms it, if that comes by the deadline.
    pub(super) awaiting_focus: Option<AwaitedJump>,
    /// Tabs opened from report windows into terminal windows that were asked to take focus, one
    /// per report window: unless the terminal window's focus arrives by the deadline, that report
    /// shows a hint.
    pub(super) awaiting_redirect: Vec<AwaitedRedirect>,
}

/// A redirected tab whose terminal window was asked to take keyboard focus.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AwaitedRedirect {
    /// The report window the key was pressed in, where the hint shows.
    pub(super) report: WindowId,
    /// The terminal window the tab opened in.
    pub(super) target: WindowId,
    /// When the hint shows if focus has not arrived.
    pub(super) deadline: std::time::Instant,
}

/// A jump announced only once its target window gains native focus.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AwaitedJump {
    /// The window the key was pressed in.
    pub(super) source: WindowId,
    /// The window asked to come forward.
    pub(super) target: WindowId,
    /// Its tab number, one-based, and why it needs the user.
    pub(super) tab: usize,
    pub(super) kind: sonicterm_ui::tabs::MarkKind,
    /// After this, a focus gain no longer confirms the jump.
    pub(super) deadline: std::time::Instant,
}

/// How long a jump waits for its window's focus before it is never said.
pub(super) const JUMP_FOCUS_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

impl App {
    /// Record a native focus edge of `win_id` for focus reports: a gain makes it the keyboard
    /// window, and a blur clears it only while it is the keyboard window, so a late blur of a
    /// window that already lost focus to another moves nothing.
    pub(super) fn note_keyboard_focus(&mut self, win_id: WindowId, focused: bool) {
        let previous = self.focus_report.keyboard_window;
        if focused {
            if let Some(previous) = previous.filter(|previous| *previous != win_id) {
                // Focus arrived before the previous window's blur: its held keys and buttons are
                // released now, as its blur would, so its program sees them before its focus loss.
                self.release_window_native_keys(previous);
                self.release_held_pointer(previous);
            }
            self.focus_report.keyboard_window = Some(win_id);
            self.confirm_awaited_jump(win_id);
            // A redirected tab's window took focus, so no hint is needed for it.
            self.focus_report.awaiting_redirect.retain(|wait| wait.target != win_id);
        } else if previous == Some(win_id) {
            // When: previous is win_id, its blur leaves no SonicTerm window focused.
            self.focus_report.keyboard_window = None;
        }
    }

    /// `win_id` gained focus: a jump awaiting it, still in time, is said now; any other waiting
    /// jump is dropped, since focus went elsewhere.
    fn confirm_awaited_jump(&mut self, win_id: WindowId) {
        let Some(jump) = self.focus_report.awaiting_focus.take() else {
            // When: `awaiting_focus` is None, no jump waits for focus.
            return;
        };
        if jump.target == win_id && (self.dispatch_clock)() <= jump.deadline {
            self.announce_jump((jump.source, jump.target), jump.tab, jump.kind);
        }
    }

    /// After a tab opened from report window `report` in `target`, which was asked to take focus:
    /// wait up to [`JUMP_FOCUS_WAIT`] for its focus before the report shows a hint.
    pub(super) fn await_redirect_focus(&mut self, report: WindowId, target: WindowId) {
        let deadline = (self.dispatch_clock)() + JUMP_FOCUS_WAIT;
        // A newer tab from the same report replaces its wait; another report's wait is kept.
        self.focus_report.awaiting_redirect.retain(|wait| wait.report != report);
        self.focus_report.awaiting_redirect.push(AwaitedRedirect { report, target, deadline });
    }

    /// Show, once, the hint for each redirected tab whose window's focus did not come by its
    /// deadline; returns when to look again while one still waits.
    pub(super) fn sync_redirect_focus_hint(
        &mut self,
        now: std::time::Instant,
    ) -> Option<std::time::Instant> {
        let (due, waiting): (Vec<AwaitedRedirect>, Vec<AwaitedRedirect>) =
            self.focus_report.awaiting_redirect.iter().partition(|wait| now >= wait.deadline);
        self.focus_report.awaiting_redirect = waiting;
        let open: Vec<WindowId> = due
            .iter()
            .map(|wait| wait.report)
            .filter(|report| self.registry.windows.contains_key(report))
            .collect();
        for report in open {
            let message = self.i18n.translate("report-redirect-not-focused");
            self.show_notification_for_kind(
                super::FrontmostKind::Child(report),
                sonicterm_ui::overlays::NotificationLevel::Info,
                message,
            );
        }
        self.focus_report.awaiting_redirect.iter().map(|wait| wait.deadline).min()
    }

    /// The wait fold's report-hint step at `now`: the hints due are shown, and the wake for the
    /// next one still waiting is returned.
    pub(in crate::app) fn focus_hint_wake(
        &mut self,
        now: std::time::Instant,
    ) -> Option<super::redraw::DueWork> {
        // A redirected tab's window may still take focus; wake to show the hint if it does not.
        self.sync_redirect_focus_hint(now).map(|deadline| super::redraw::DueWork {
            owner: None,
            cause: super::redraw::DueCause::StatusLine,
            deadline,
        })
    }

    /// The window the platform last reported focused.
    pub(super) fn keyboard_window(&self) -> Option<WindowId> {
        self.focus_report.keyboard_window
    }

    /// The pane that holds keyboard focus now: the active pane of the keyboard window's active
    /// tab, when that window still exists.
    fn keyboard_focused_pane(&mut self) -> Option<u64> {
        let keyboard_window = self.focus_report.keyboard_window?;
        let Some(window) = self.registry.windows.get(&keyboard_window) else {
            // When: the keyboard window closed without a blur, no window holds focus; forgetting
            // it means a later window that reuses its native id is not taken as focused.
            self.focus_report.keyboard_window = None;
            return None;
        };
        let pane_id = window.tab_states.get(window.tabs.active_index())?.active_pane;
        window.panes.contains_key(&pane_id).then_some(pane_id)
    }

    /// Report a change of the pane holding keyboard focus: `CSI O` to the pane that lost it, then
    /// `CSI I` to the pane that gained it, each only while that pane asks for focus reports. A
    /// pane that closed with focus is not written to; the holder simply moves on.
    pub(super) fn settle_focus_reports(&mut self) {
        let focused = self.keyboard_focused_pane();
        let previous = self.focus_report.holder;
        if previous == focused {
            // When: previous equals focused, the same pane holds focus and nothing is reported.
            return;
        }
        self.focus_report.holder = focused;
        for (pane_id, gained) in [(previous, false), (focused, true)] {
            let Some(pane_id) = pane_id else {
                // When: pane_id is None, there is no pane on this side of the move.
                continue;
            };
            let reporting = self.registry.pane(pane_id).is_some_and(|pane| {
                crate::app::frame_counters::lock_parser(&pane.parser).focus_reporting_enabled()
            });
            if reporting {
                let bytes: &[u8] = if gained { b"\x1b[I" } else { b"\x1b[O" };
                self.write_to_pane(pane_id, bytes.to_vec(), PtyInputSource::FocusReport);
            }
        }
    }
}

#[cfg(test)]
impl App {
    /// The window focus reports take as focused.
    pub(super) fn focus_report_keyboard_window(&self) -> Option<WindowId> {
        self.focus_report.keyboard_window
    }
}

#[cfg(test)]
#[path = "focus_report_tests.rs"]
mod focus_report_tests;
