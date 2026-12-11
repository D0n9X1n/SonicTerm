//! Tab-icon policy application and generated-label refresh.

use sonicterm_cfg::config::Config;
use sonicterm_ui::tab_icons::{set_tab_icon_policy, tab_icon_policy, TabIconPolicy};

use super::App;

impl App {
    /// Resolve one reload policy and refresh only formatter-owned labels in terminal windows.
    pub(super) fn apply_tab_icon_policy(&mut self, config: &Config) {
        let (icons, warnings) = sonicterm_cfg::tab_icons::resolve_tab_icons(&config.tab_icons);
        for warning in warnings {
            tracing::warn!(target: "sonicterm-cfg", "{warning}");
        }
        // Keep the prior immutable policy alive until all generated labels have been replaced.
        let previous = tab_icon_policy();
        set_tab_icon_policy(TabIconPolicy::new(icons));
        for window in self.registry.windows.values_mut() {
            if window.role.is_report() {
                // When: this window is a report, its fixed title does not belong to the terminal formatter.
                continue;
            }
            for (index, state) in window.tab_states.iter().enumerate() {
                if !window.tabs.tabs().get(index).is_some_and(|tab| tab.label_source_pane.is_some())
                {
                    // When: the tab has no generated provenance, preserve literal launch, script, and user titles.
                    continue;
                }
                let Some(pane) = window.panes.get(&state.active_pane) else {
                    // When: the active pane is absent during topology changes, keep the current label.
                    continue;
                };
                let parser = super::frame_counters::lock_parser(&pane.parser);
                super::tab_state::refresh_tab_title(
                    &mut window.tabs,
                    index,
                    state.active_pane,
                    pane,
                    &parser,
                );
            }
        }
        drop(previous);
    }
}

#[cfg(test)]
#[path = "tab_icon_reload_tests.rs"]
mod tab_icon_reload_tests;
