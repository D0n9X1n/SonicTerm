//! Showing config, theme and keymap files that did not load: one notification names each file, the
//! line and the reason, and goes away once every file loads.

use sonicterm_cfg::file_problem::FileProblem;
use sonicterm_ui::{i18n::I18n, overlays::NotificationLevel};

use super::App;

/// The last load's problem of each file, kept until that file loads cleanly.
#[derive(Debug, Default)]
pub(in crate::app) struct LoadProblems {
    /// The config file's problem.
    pub(in crate::app) config: Option<FileProblem>,
    /// The theme file's problem.
    pub(in crate::app) theme: Option<FileProblem>,
    /// The keymap file's problem: it did not load, or a binding was left out.
    pub(in crate::app) keymap: Option<FileProblem>,
    /// The message last shown for them, so a clean load takes down only its own notification.
    shown: Option<String>,
}

impl LoadProblems {
    /// One line for each file that has a problem, or `None` when all of them loaded.
    fn message(&self, i18n: &I18n) -> Option<String> {
        let files = [("config", &self.config), ("theme", &self.theme), ("keymap", &self.keymap)];
        let lines: Vec<String> = files
            .into_iter()
            .filter_map(|(name, problem)| Some((name, problem.as_ref()?)))
            .map(|(name, problem)| {
                let file = problem.file.as_deref().unwrap_or(name);
                let line = problem.line.map(|line| line.to_string());
                let mut args = vec![("file", file), ("reason", problem.reason.as_str())];
                let key = match line.as_deref() {
                    Some(line) => {
                        args.push(("line", line));
                        "load-problem-line"
                    }
                    None => "load-problem",
                };
                i18n.t_args(key, Some(&args))
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

impl App {
    /// Show what is wrong with the config, theme and keymap files in the frontmost window, after a
    /// startup or reload recorded it. When everything loaded, take down the notification of an
    /// earlier problem, wherever it is still up, and leave every other one.
    pub(in crate::app) fn show_load_problems(&mut self) {
        let message = self.configs.load_problems.message(&self.i18n);
        let earlier = std::mem::replace(&mut self.configs.load_problems.shown, message.clone());
        for window in self.registry.windows.values_mut() {
            let shows_earlier = window
                .notification
                .as_ref()
                .is_some_and(|bubble| earlier.as_ref() == Some(&bubble.message));
            if shows_earlier {
                window.notification = None;
                window.request_window_redraw();
            }
        }
        if let Some(message) = message {
            let kind = self.frontmost_kind();
            self.show_notification_for_kind(kind, NotificationLevel::Error, message);
        }
    }
}

#[cfg(test)]
#[path = "load_problems_tests.rs"]
mod load_problems_tests;
