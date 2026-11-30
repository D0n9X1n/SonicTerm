//! The `run_in_new_tab` action: a configured program in a new tab, no shell.

use std::ffi::OsString;

use sonicterm_types::{CommandLaunch, CwdSource, RunCwd, RunInNewTab};

use super::pane_launch::PaneLaunch;
use super::{App, FrontmostKind};

impl App {
    /// Open one new tab in the frontmost terminal window running `run`'s argv exactly, with no
    /// shell, in its folder and under its label, and focus it. The program is resolved at spawn;
    /// a failure is written into the pane and posted, never retried through a shell.
    pub(in crate::app) fn run_in_new_tab(&mut self, run: &RunInNewTab) {
        let child = match self.frontmost_kind() {
            FrontmostKind::Child(id) => Some(id),
            FrontmostKind::Main | FrontmostKind::None | FrontmostKind::Other => None,
        };
        let source = child.or(self.registry.main_window_id);
        let inherited = PaneLaunch::from_window(
            source.and_then(|id| self.registry.windows.get(&id)),
            &self.local_hostname,
        );
        let (cwd, cwd_source) = match &run.cwd {
            // A reported folder that no longer exists falls back to home, as New Tab's shell does.
            RunCwd::Current => match inherited.cwd.filter(|cwd| cwd.is_dir()) {
                Some(cwd) => (Some(cwd), Some(CwdSource::Dir)),
                None => (crate::launch_cli::home_dir(), Some(CwdSource::Home)),
            },
            RunCwd::Home => (crate::launch_cli::home_dir(), Some(CwdSource::Home)),
            RunCwd::Path(path) => (Some(path.clone()), Some(CwdSource::Dir)),
        };
        let mut argv = run.argv.iter().map(OsString::from);
        let Some(program) = argv.next() else {
            // When: argv is empty, which a loaded binding never is, there is nothing to run.
            return;
        };
        let launch = PaneLaunch {
            cwd,
            cwd_source,
            command: Some(CommandLaunch { program, args: argv.collect() }),
            ..PaneLaunch::default()
        };
        // The tab's automatic title starts as the program's file name; a configured title is
        // its custom name below, never the template an index is read from.
        let title = RunInNewTab { title: None, ..run.clone() }.label();
        let mut target = None;
        // The frontmost child gets the tab unless it declines.
        if let Some(id) = child {
            if self.spawn_tab_in_child_with(id, &launch, Some(title.clone())) {
                // The child took the tab: it is open and focused there.
                target = Some(id);
            } else {
                // When: `spawn_tab_in_child_with` declined, the child closed between focus and
                // dispatch, so the main window takes the tab.
                self.registry.frontmost_window = None;
            }
        }
        let target = match target {
            Some(id) => id,
            None => {
                // When: `target` is None, no child took the tab, so the main window opens it.
                let Some(main_id) = self.registry.main_window_id.filter(|_| self.main().is_some())
                else {
                    // When: there is no main window, the tab has nowhere to go, so nothing starts.
                    return;
                };
                if self.read_only_active_for_kind(FrontmostKind::Main) {
                    // When: `read_only_active_for_kind(Main)` holds, main refuses a new pane as it
                    // refuses New Tab.
                    return;
                }
                self.new_tab_with_launch(title, launch);
                if self.main_is_hidden() {
                    // The hidden main window is shown so the program is never left unseen.
                    self.show_main_window();
                }
                main_id
            }
        };
        let Some(window) = self.registry.windows.get_mut(&target) else {
            // When: the target window closed meanwhile, there is no tab to finish.
            return;
        };
        let last = window.tabs.len().saturating_sub(1);
        window.tabs.activate(last);
        if let (Some(_), Some(tab)) = (run.title.as_ref(), window.tabs.tabs().get(last)) {
            // A configured title is the tab's name, as a rename is: the program's own title and
            // folder never replace it. It is the printable label the palette shows too.
            let id = tab.id;
            window.tabs.set_custom_title(id, run.label());
        }
    }
}

#[cfg(test)]
#[path = "run_in_new_tab_tests.rs"]
mod run_in_new_tab_tests;
