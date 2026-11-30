//! Pane teardown when a pane's child process ends.
//!
//! A shell that exits leaves its pane holding a dead grid. Closing that pane
//! is what a user typing `exit` means, but it also destroys their scrollback,
//! so it happens only on evidence that the exit was clean. An unclean exit —
//! or one whose status could not be read — leaves the pane on screen with
//! whatever killed it still legible.

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use sonicterm_types::PaneExitStatus;
use sonicterm_vt::vt::Parser;
use winit::window::WindowId;

use super::{child_window, App};

/// How long the VT loop waits for an exited child to become observable.
///
/// EOF on the pty master and the child becoming reapable are two events with
/// no ordering between them, so a single probe at EOF can read "still
/// running" for a shell that has already gone. The wait is bounded because
/// the answer is only worth having promptly: past this, the pane stays open,
/// which is the same outcome as an unclean exit and costs the user nothing
/// but a stale tab they can close.
const CHILD_EXIT_OBSERVE_TIMEOUT: Duration = Duration::from_millis(250);
/// Gap between exit observations while waiting.
const CHILD_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How the pane's child exited, waiting briefly for it to become observable.
///
/// `Unknown` means the child outlived the wait, the probe failed, or no status
/// was recorded. Callers must not read that as a crash: it decides only that
/// the pane stays open, never that it closes.
pub(in crate::app) fn observe_child_exit_status(
    probe: &sonicterm_io::pty::PtyChildExitProbe,
) -> sonicterm_types::PaneExitStatus {
    use sonicterm_types::PaneExitStatus;
    let deadline = Instant::now() + CHILD_EXIT_OBSERVE_TIMEOUT;
    loop {
        match probe.has_exited() {
            Ok(true) => {
                // When: has_exited returns Ok(true), report the child's recorded exit status.
                return probe.exit_status().unwrap_or(PaneExitStatus::Unknown);
            }
            Ok(false) => {
                // When: has_exited returns Ok(false), keep polling until the observation deadline.
            }
            Err(error) => {
                // When: has_exited returns Err(error), preserve an unknown exit classification.
                tracing::debug!(%error, "failed to observe pane child exit");
                return PaneExitStatus::Unknown;
            }
        }
        if Instant::now() >= deadline {
            // When: Instant::now reaches deadline, stop waiting and preserve an unknown result.
            return PaneExitStatus::Unknown;
        }
        std::thread::sleep(CHILD_EXIT_POLL_INTERVAL);
    }
}

/// Write `text` into a pane's own grid as one line, never to its PTY.
///
/// Control characters are replaced first, so a program name or signal name
/// cannot drive the terminal. The line starts on a fresh row with default attributes.
/// Callers whose pane is already published must call
/// [`publish_grid_change`](super::spawn_pane::publish_grid_change) afterwards, as
/// [`App::write_exit_status_line`] does; only a pane still being built, which no reader can name
/// yet, writes without publishing.
pub(super) fn write_local_line(parser: &Arc<Mutex<Parser>>, text: &str) {
    let printable = sonicterm_types::replace_control_characters(text);
    let bytes = format!("\x1b[0m\r\n{printable}\r\n").into_bytes();
    let mut guard = crate::app::frame_counters::lock_parser(parser);
    let _ = guard.advance(&bytes);
    guard.grid_mut().mark_all_dirty();
}

/// Where an exited pane sits in the window/tab topology.
struct ExitedPaneSite {
    /// The window holding the pane.
    window: WindowId,
    /// Index of the pane's tab within that window.
    tab_index: usize,
    /// Whether the pane is its tab's only leaf, so closing it empties the tab.
    sole_leaf: bool,
    /// Whether the pane's tab is its window's active tab, so closing a split leaf refits the
    /// surviving panes on screen; a split in a background tab is refitted when it is shown.
    visible_tab: bool,
}

impl App {
    /// Write a command's failure `message` into its pane's grid and post it as a notification.
    pub(super) fn report_launch_failure(&self, parser: &Arc<Mutex<Parser>>, message: String) {
        write_local_line(parser, &message);
        self.post_event(super::UserEvent::LaunchFailed { message });
    }

    /// Post `event` to the event loop; under test with no loop, record it instead.
    fn post_event(&self, event: super::UserEvent) {
        match self.event_loop_proxy.as_ref() {
            Some(proxy) => {
                // When: `event_loop_proxy` is set, the event loop receives `event`.
                let _ = proxy.send_event(event);
            }
            None => {
                // Headless: a test records `event`; production always has a loop.
                #[cfg(test)]
                self.testing.test_posted_events.borrow_mut().push(event);
                #[cfg(not(test))]
                drop(event);
            }
        }
    }

    /// Act on a pane whose child process ended.
    ///
    /// `status` is the classification made by that pane's VT worker before it
    /// exited. Only `Code(0)` closes the pane, and only when it was not
    /// launched with `--hold`. `Unknown` holds the pane open exactly as an
    /// unclean exit does: closing on our own uncertainty would discard a
    /// user's scrollback to no purpose. A held pane gets one local status
    /// line in its grid; a repeated report for the same pane does nothing.
    pub(super) fn handle_pane_process_exited(&mut self, pane_id: u64, status: PaneExitStatus) {
        // Any exit, clean or not, clears the pane's process name and warning; an unclean pane stays.
        self.clear_exited_foreground(pane_id, std::time::Instant::now());
        let mut status_ended = false;
        if let Some(pane) = self.registry.pane_mut(pane_id) {
            // When: the exited pane is still live, its phase resets and its first status is kept.
            // The shell is gone, so no prompt is confirmed; the last command is kept.
            pane.command_state.phase = super::CommandPhase::Unknown;
            // The program is gone, so its working, blocked and idle reports end; done and error
            // stay until the user sees them.
            status_ended = pane.end_transient_program_status();
            // Recorded before the repeat check below, so a waiter sees the first status and a
            // repeated report cannot replace it.
            let _ = pane.exit_status.set(status.clone());
            // Announced after the cell is set, so a woken exit wait finds the status.
            pane.change_signal.notify();
        }
        if status_ended {
            // The tab marker follows at once, even for a pane in an inactive tab or split.
            self.redraw_window_of_pane(pane_id);
        }
        let Some(hold) = self.mark_exit_reported(pane_id) else {
            // When: `mark_exit_reported` finds no live pane, or one already reported, nothing remains to do.
            return;
        };
        if hold || !status.is_clean() {
            // When: `hold` is set or `status` is not clean, keep the pane and its scrollback, and say why.
            tracing::debug!(
                pane = pane_id,
                ?status,
                hold,
                "pane child exited; holding the pane open"
            );
            self.write_exit_status_line(pane_id, &status);
            return;
        }
        let Some(site) = self.locate_exited_pane(pane_id) else {
            // When: `locate_exited_pane(pane_id)` returns no `site`, teardown raced and nothing remains to close.
            return;
        };
        // Retires the pane in every case; for a split it also closes the tree node, and in the
        // window's active tab it resizes the survivor. A sole leaf stays in its tab's tree for the
        // tab close below.
        let closed = self.close_pty_pane(pane_id);
        let survivor_resized = closed && !site.sole_leaf && site.visible_tab;
        tracing::debug!(
            pane = pane_id,
            ?status,
            closed,
            sole_leaf = site.sole_leaf,
            survivor_resized,
            "pane child exited cleanly; pane closed"
        );
        if !site.sole_leaf {
            // When: `site.sole_leaf` is false, the tab keeps its other panes and stays open.
            return;
        }
        // The tab's only pane is gone, so the tab has nothing left to show; `close_pty_pane` leaves
        // a sole leaf in its tree, so the tab itself closes here.
        tracing::info!(
            pane = pane_id,
            tab = site.tab_index,
            "pane child exited cleanly and emptied its tab; closing the tab"
        );
        if Some(site.window) == self.registry.main_window_id {
            self.close_tab_at(site.tab_index);
            // A window with no tabs is not a state the app should be able to
            // reach, and this is the same reaper the keymap's tab close uses.
            self.reap_empty_main_window_after_close();
            if let Some(window) = self.main_window() {
                crate::app::frame_counters::request_native_redraw(window);
            }
        } else {
            // When: `site.window` is a child, close through its child-local tab/window reaper.
            // Reaps its own window when the last tab goes.
            self.close_tab_at_in_child(site.window, site.tab_index);
        }
    }

    /// Mark `pane_id`'s exit as handled and return its hold flag; `None` if absent or already marked.
    fn mark_exit_reported(&mut self, pane_id: u64) -> Option<bool> {
        let pane = self.registry.pane_mut(pane_id)?;
        if pane.exit_reported {
            // When: `exit_reported` is already set, the status line exists and the close was decided.
            return None;
        }
        pane.exit_reported = true;
        Some(pane.hold_on_exit)
    }

    /// Write `status`'s line into the held pane's grid and redraw its window.
    fn write_exit_status_line(&mut self, pane_id: u64, status: &PaneExitStatus) {
        let Some(window) =
            self.registry.windows.values_mut().find(|window| window.panes.contains_key(&pane_id))
        else {
            // When: no window holds `pane_id`, it closed after its exit was marked.
            return;
        };
        let pane = &window.panes[&pane_id];
        write_local_line(&pane.parser, &status.status_line());
        // Published after the parser guard is released, so a `wait_for` sleeping on this pane
        // scans the status line instead of skipping a generation that never moved.
        super::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        window.request_window_redraw();
    }

    /// Find the window and tab holding `pane_id`.
    fn locate_exited_pane(&self, pane_id: u64) -> Option<ExitedPaneSite> {
        self.registry.windows.iter().find_map(|(window_id, window)| {
            window.tab_states.iter().enumerate().find_map(|(tab_index, tab_state)| {
                // Membership and the leaf count need no allocated leaf list.
                tab_state.tree.contains_pane(pane_id).then_some(ExitedPaneSite {
                    window: *window_id,
                    tab_index,
                    sole_leaf: tab_state.tree.leaf_count() == 1,
                    visible_tab: tab_index == window.tabs.active_index(),
                })
            })
        })
    }
}

impl App {
    pub(super) fn close_pty_pane(&mut self, pane_id: u64) -> bool {
        let mut retired = None;
        let mut resize_main = false;
        let mut redraw_main = false;

        if let Some(main) = self.main_mut() {
            // When: `main_mut` resolves a window, so its tabs are searched for
            // the pane before any child window is considered.
            let active_tab = main.tabs.active_index();
            for (tab_idx, tab_state) in main.tab_states.iter_mut().enumerate() {
                let leaves = tab_state.tree.leaves();
                if !leaves.contains(&pane_id) {
                    // When: this tab's `leaves` exclude `pane_id`, so its split
                    // tree does not hold the pane being closed.
                    continue;
                }
                if leaves.len() > 1 && tab_state.tree.close(pane_id) {
                    if tab_state.active_pane == pane_id {
                        tab_state.active_pane = leaves
                            .into_iter()
                            .find(|id| *id != pane_id)
                            .unwrap_or(tab_state.active_pane);
                        // The search was scanning the grid that just went
                        // away. Its matches, their coordinates, and the
                        // revision it recorded all describe that grid.
                        if let Some(search) = tab_state.search.as_mut() {
                            search.invalidate_for_new_grid();
                        }
                    }
                    if tab_idx == active_tab {
                        resize_main = true;
                        redraw_main = true;
                    }
                }
                break;
            }
            retired = main.remove_pane(pane_id);
        }

        if resize_main {
            self.resize_visible_panes();
        }
        if redraw_main {
            if let Some(window) = self.main_window() {
                crate::app::frame_counters::request_native_redraw(window);
            }
        }
        if let Some(pane) = retired {
            // When: retired holds the main pane, transfer its PTY before returning without scanning child windows.
            self.retire_pane(pane);
            return true;
        }

        for child in self.registry.windows.values_mut() {
            let mut resize_child = false;
            let mut redraw_child = false;
            let active_tab = child.tabs.active_index();
            for (tab_idx, tab_state) in child.tab_states.iter_mut().enumerate() {
                let leaves = tab_state.tree.leaves();
                if !leaves.contains(&pane_id) {
                    // When: this tab's `leaves` exclude `pane_id`, so this child's
                    // split tree does not hold the pane being closed.
                    continue;
                }
                if leaves.len() > 1 && tab_state.tree.close(pane_id) {
                    if tab_state.active_pane == pane_id {
                        tab_state.active_pane = leaves
                            .into_iter()
                            .find(|id| *id != pane_id)
                            .unwrap_or(tab_state.active_pane);
                        // The search was scanning the grid that just went
                        // away. Its matches, their coordinates, and the
                        // revision it recorded all describe that grid.
                        if let Some(search) = tab_state.search.as_mut() {
                            search.invalidate_for_new_grid();
                        }
                    }
                    if tab_idx == active_tab {
                        resize_child = true;
                        redraw_child = true;
                    }
                }
                break;
            }
            if let Some(pane) = child.remove_pane(pane_id) {
                // When: remove_pane returns custody, finish child layout before ending the window borrow and retiring its PTY.
                if resize_child {
                    child_window::resize_visible_panes_in_child(child);
                }
                if redraw_child {
                    child.request_window_redraw();
                }
                retired = Some(pane);
                break;
            }
        }

        if let Some(pane) = retired {
            self.retire_pane(pane);
            true
        } else {
            // When: retired is empty, no window owned the requested pane and no native teardown was submitted.
            false
        }
    }
}

#[cfg(test)]
#[path = "pane_exit_tests.rs"]
mod pane_exit_tests;
