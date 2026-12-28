//! The question before a pane, tab or window closes, or SonicTerm quits, while a program would end
//! with it.
//!
//! `[terminal] confirm_close` decides when to ask. `"running"` asks only when a pane runs something
//! other than the shell it was started with, waiting at its prompt. The check reads local process
//! metadata once and waits for nobody, so a program that is stuck or ignores everything is asked
//! about and then closed like any other. The page is the command palette's confirm page in the
//! window that closes, with Cancel highlighted; only Apply on that same page closes anything.
//!
//! Only what the user closes asks. A pane whose program ended, and a pane an agent closes, do not.

use sonicterm_cfg::{config::ConfirmClose, keymap::Action};
use sonicterm_io::terminal_holder::{terminal_holders, TerminalHolder};
use sonicterm_types::{classify_shell, normalize_proc_name, ShellDialect};
use sonicterm_ui::tabs::TabId;
use winit::window::WindowId;

use super::{App, CommandPhase, PaneState};

/// Most programs the page names; the rest are counted.
const MAX_NAMED_PROGRAMS: usize = 5;

/// Longest program name the page shows, in characters.
const MAX_NAME_CHARS: usize = 40;

/// What a close ends. It names stable ids, so an answer never closes something that took the place
/// of what the page asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum CloseTarget {
    /// One pane.
    Pane(u64),
    /// One tab with all its panes.
    Tab { window: WindowId, tab: TabId },
    /// One terminal window with all its tabs.
    Window(WindowId),
    /// Every window.
    App,
}

/// A close waiting for the user's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct PendingClose {
    /// The palette session that shows the page; an answer on any other session closes nothing.
    session: u64,
    target: CloseTarget,
}

/// The name of the program that would end with a pane, empty when it cannot be read; `None` when
/// only an idle shell would.
///
/// `launched` is the program a direct launch started instead of a shell, and `shell` the path the
/// pane was started with. A shell can be replaced by `exec`, so its process must still look like
/// one. `in_command` is the shell integration's own word, which only WSL needs: Windows cannot see
/// what runs inside it. An unreadable `holder` counts as a program, since ending one unasked is the
/// worse mistake.
fn running_program(
    launched: Option<&str>,
    shell: &str,
    holder: Option<TerminalHolder>,
    in_command: bool,
) -> Option<String> {
    let Some(TerminalHolder { name, is_root }) = holder else {
        // When: `holder` is `None`, nothing proves the shell is idle.
        return Some(String::new());
    };
    if name == "wsl" && is_root && in_command {
        // When: `in_command` inside `wsl`, its Linux side runs a program Windows cannot name.
        return Some(String::new());
    }
    let started_as_shell = launched.is_none();
    let is_shell = classify_shell(&name) != ShellDialect::Unknown
        || (started_as_shell && (name.is_empty() || name == normalize_proc_name(shell)));
    (!(is_root && is_shell)).then_some(name)
}

/// `name` as the page shows it: control characters replaced, and cut to [`MAX_NAME_CHARS`].
fn shown_name(name: &str) -> String {
    let printable = sonicterm_types::replace_control_characters(name);
    printable.chars().take(MAX_NAME_CHARS).collect()
}

impl App {
    /// Ask before `action` closes something in `window`; `true` when the page opened, so the caller
    /// must not run it. Actions that close nothing are never asked about.
    pub(super) fn ask_before_close_action(
        &mut self,
        action: &Action,
        window: Option<WindowId>,
    ) -> bool {
        let target = match action {
            Action::QuitApp => Some(CloseTarget::App),
            Action::CloseTab | Action::ClosePane | Action::CloseActivePaneOrTab => {
                window.and_then(|window| self.active_close_target(action, window))
            }
            _ => None,
        };
        target.is_some_and(|target| self.ask_before_close(target, window))
    }

    /// What `action` closes in `window`: its active pane while the tab has another, else its tab.
    fn active_close_target(&self, action: &Action, window: WindowId) -> Option<CloseTarget> {
        let state = self.registry.windows.get(&window)?;
        let tab = state.tab_states.get(state.tabs.active_index())?;
        if *action != Action::CloseTab && tab.tree.leaf_count() > 1 {
            // When: the tab has several panes, the pane actions close only the active one.
            return Some(CloseTarget::Pane(tab.active_pane));
        }
        Some(CloseTarget::Tab { window, tab: state.tabs.active()?.id })
    }

    /// Ask before closing `target`; `true` when the page opened in its window, so the caller must
    /// not close it now. `source` is the window a quit came from. Asking again replaces the page.
    pub(super) fn ask_before_close(
        &mut self,
        target: CloseTarget,
        source: Option<WindowId>,
    ) -> bool {
        let policy = self.config.terminal.confirm_close;
        if policy == ConfirmClose::Never {
            // When: `policy` is `Never`, no process is looked at.
            return false;
        }
        let panes = self.panes_ended_by(target);
        let running = self.running_programs(&panes);
        if panes.is_empty() || (running.is_empty() && policy == ConfirmClose::Running) {
            // When: `panes` holds no terminal, or none is `running` a program, nothing can be lost.
            return false;
        }
        let Some(host) = self.close_page_host(target, source) else {
            // When: `close_page_host` finds no window for the page, the close goes on unasked.
            return false;
        };
        self.open_close_page(target, host, &running);
        true
    }

    /// Every pane of a terminal window that `target` ends; report windows run no program.
    fn panes_ended_by(&self, target: CloseTarget) -> Vec<u64> {
        let windows = self.registry.windows.iter().filter(|(_, window)| !window.role.is_report());
        let mut panes = Vec::new();
        for (id, window) in windows {
            for (state, tab) in window.tab_states.iter().zip(window.tabs.tabs()) {
                let whole_tab = match target {
                    CloseTarget::Pane(_) => false,
                    CloseTarget::Tab { window, tab: closing } => window == *id && closing == tab.id,
                    CloseTarget::Window(closing) => closing == *id,
                    CloseTarget::App => true,
                };
                let ends = |pane: &u64| whole_tab || target == CloseTarget::Pane(*pane);
                panes.extend(state.tree.leaves().into_iter().filter(ends));
            }
        }
        panes
    }

    /// The programs that would end with `panes`, by name; an unreadable name is empty.
    fn running_programs(&self, panes: &[u64]) -> Vec<String> {
        #[cfg(test)]
        if let Some(running) = &self.testing.test_running_programs {
            // When: `test_running_programs` is set, a test names what each pane runs.
            return panes.iter().filter_map(|pane| running.get(pane).cloned()).collect();
        }
        let live: Vec<(&PaneState, &str, u32)> = panes
            .iter()
            .filter_map(|&pane| {
                let pane = self.pane_by_id(pane)?;
                let pty = pane.pty.as_ref().filter(|pty| !pty.exit_observed().is_exited())?;
                Some((pane, pty.shell_program_path(), pty.pid()?))
            })
            .collect();
        let roots: Vec<u32> = live.iter().map(|(_, _, pid)| *pid).collect();
        live.into_iter()
            .zip(terminal_holders(&roots))
            .filter_map(|((pane, shell, _), holder)| {
                let in_command = matches!(pane.command_state.phase, CommandPhase::Running { .. });
                running_program(pane.launched_program.as_deref(), shell, holder, in_command)
            })
            .collect()
    }

    /// The window that shows the page: the one that closes, or for a quit `source`, else the main
    /// window, else any other. A hidden window or a report cannot show it.
    fn close_page_host(&self, target: CloseTarget, source: Option<WindowId>) -> Option<WindowId> {
        let shows = |id: &WindowId| {
            let window = self.registry.windows.get(id);
            window.is_some_and(|window| !window.hidden && !window.role.is_report())
        };
        match target {
            CloseTarget::Pane(pane) => self.registry.window_of_pane(pane).filter(shows),
            CloseTarget::Tab { window, .. } | CloseTarget::Window(window) => {
                Some(window).filter(shows)
            }
            CloseTarget::App => source
                .filter(shows)
                .or(self.registry.main_window_id.filter(shows))
                .or_else(|| self.registry.windows.keys().copied().find(shows)),
        }
    }

    /// Open the page for `target` in `host`, naming the `running` programs. An open palette page is
    /// replaced as if it were cancelled.
    fn open_close_page(&mut self, target: CloseTarget, host: WindowId, running: &[String]) {
        let title = match target {
            CloseTarget::Pane(_) => "close-confirm-title-pane",
            CloseTarget::Tab { .. } => "close-confirm-title-tab",
            CloseTarget::Window(_) => "close-confirm-title-window",
            CloseTarget::App => "close-confirm-title-quit",
        };
        let apply =
            if target == CloseTarget::App { "close-confirm-quit" } else { "close-confirm-apply" };
        let mut items: Vec<String> = running
            .iter()
            .take(MAX_NAMED_PROGRAMS)
            .map(|name| match shown_name(name).as_str() {
                "" => self.i18n.translate("close-confirm-running-unnamed"),
                name => self.i18n.t_args("close-confirm-running", Some(&[("name", name)])),
            })
            .collect();
        if let Some(more) = running.len().checked_sub(MAX_NAMED_PROGRAMS).filter(|more| *more > 0) {
            // More programs run than the page names, so it says how many it left out.
            let count = more.to_string();
            items.push(self.i18n.t_args("close-confirm-more", Some(&[("count", &count)])));
        }
        // A picker that previews a font or theme gives the original back before its page goes.
        self.close_picker(false);
        if self.interaction.command_palette.is_open() {
            self.request_redraw_for_overlay(self.interaction.palette_attached_window);
        }
        self.interaction.palette_pointer_capture = None;
        self.interaction.window_rename_target = None;
        self.interaction.tab_edit_target = None;
        self.interaction.command_palette.start_confirm(
            self.i18n.translate(title),
            self.i18n.translate(apply),
            self.i18n.translate("close-confirm-cancel"),
            items,
        );
        let attached = (Some(host) != self.registry.main_window_id).then_some(host);
        self.interaction.palette_attached_window = attached;
        self.interaction.pending_close =
            Some(PendingClose { session: self.interaction.command_palette.session(), target });
        if self.registry.frontmost_window != Some(host) {
            // A window closed from the taskbar can be behind others, which would hide its question.
            self.focus_native_window(host);
        }
        self.request_redraw_for_overlay(attached);
    }

    /// Answer the open close page, closing it; `false`, changing nothing, when the open confirm page
    /// is not one. Only `apply` closes what the page asked about.
    pub(in crate::app) fn answer_close_page(&mut self, apply: bool) -> bool {
        let session = self.interaction.command_palette.session();
        let Some(pending) =
            self.interaction.pending_close.take_if(|pending| pending.session == session)
        else {
            // When: no `pending_close` has this session, another owner opened the page.
            return false;
        };
        let host = self.interaction.palette_attached_window;
        self.interaction.command_palette.close();
        self.interaction.palette_attached_window = None;
        self.request_redraw_for_overlay(host);
        if apply {
            self.close_now(pending.target);
        }
        true
    }

    /// Close `target` without asking. One that is already gone, because its program ended while the
    /// page was open, changes nothing.
    fn close_now(&mut self, target: CloseTarget) {
        match target {
            CloseTarget::Pane(pane) => {
                if let Some(location) = self.locate_pane(pane) {
                    self.close_located_pane(location, pane);
                }
            }
            CloseTarget::Tab { window, tab } => {
                let index = self.registry.windows.get(&window).and_then(|state| {
                    state.tabs.tabs().iter().position(|candidate| candidate.id == tab)
                });
                if let Some(index) = index {
                    self.close_tab_in_window(window, index);
                }
            }
            CloseTarget::Window(window) => self.close_window_now(window),
            CloseTarget::App => {
                self.quit_hold = super::quit_hold::QuitHold::new();
                self.pending_exit = true;
            }
        }
    }

    /// Close `window` for its close button: at once, or after the user agrees.
    pub(super) fn request_window_close(&mut self, window: WindowId) {
        if !self.ask_before_close(CloseTarget::Window(window), Some(window)) {
            self.close_window_now(window);
        }
    }

    /// Close `window` now. The main window is hidden, because torn-out windows are independent and
    /// keep running; the app exits once no terminal window is left.
    fn close_window_now(&mut self, window: WindowId) {
        if self.registry.main_window_id == Some(window) {
            self.hide_main_window();
        } else {
            // When: `window` is torn out or a report, its own panes and native state are released.
            self.close_child_window(window);
        }
        self.request_exit_if_no_active_windows();
    }
}

#[cfg(test)]
#[path = "close_confirm_tests.rs"]
mod close_confirm_tests;
