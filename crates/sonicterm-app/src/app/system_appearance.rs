//! Following the system's light or dark appearance with a `theme` pair. macOS and Windows report it
//! through winit; on Linux `system_appearance_linux.rs` asks the desktop's settings portal.

use sonicterm_cfg::{
    theme::{Appearance, Theme},
    theme_choice::ThemeChoice,
};

use super::App;

#[cfg(target_os = "linux")]
#[path = "system_appearance_linux.rs"]
mod linux;

/// The theme appearance that suits the system's `theme`.
pub(in crate::app) fn appearance_of(theme: winit::window::Theme) -> Appearance {
    match theme {
        winit::window::Theme::Light => Appearance::Light,
        winit::window::Theme::Dark => Appearance::Dark,
    }
}

impl App {
    /// The name of the theme in use: the configured one, or a pair's for the present system.
    pub(in crate::app) fn live_theme_name(&self) -> &str {
        self.config.theme.name_for(self.configs.system_appearance)
    }

    /// Take the system's appearance before anything is drawn or started. Startup loaded a pair's
    /// dark theme, because the system can be asked only once the event loop runs.
    pub(in crate::app) fn start_following_system(&mut self, system: Option<winit::window::Theme>) {
        if let Some(system) = system {
            self.follow_system_appearance(appearance_of(system));
        }
        self.watch_system_appearance();
    }

    /// Start asking the desktop for its appearance, once, when the theme follows it. Elsewhere
    /// winit reports each change to the windows.
    pub(in crate::app) fn watch_system_appearance(&mut self) {
        #[cfg(target_os = "linux")]
        if self.config.theme.follows_system() && !self.configs.watching_appearance {
            // The watch outlives a later single theme; its reports then change nothing on screen.
            if let Some(proxy) = self.event_loop_proxy.clone() {
                self.configs.watching_appearance = linux::watch(proxy);
            }
        }
    }

    /// Remember that the system has `appearance`, and switch a `theme` pair to its theme for it in
    /// every window. A theme picker opened on such a pair is cancelled first, so it cannot bring
    /// the earlier theme back. A theme that does not load leaves the present one and is reported.
    pub(in crate::app) fn follow_system_appearance(&mut self, appearance: Appearance) {
        if self.configs.system_appearance == appearance {
            // When: system_appearance is already appearance, another window reported the same change.
            return;
        }
        let picker = self.configs.theme_picker.as_ref();
        if picker.is_some_and(|picker| picker.original_choice.follows_system()) {
            self.close_picker(false);
        }
        self.configs.system_appearance = appearance;
        if !self.config.theme.follows_system() {
            // When: follows_system is false, one theme serves both appearances.
            return;
        }
        let name = self.live_theme_name().to_owned();
        let error = match self.load_theme_file(&name) {
            Ok(mut theme) => {
                theme.apply_accessibility(&self.config.accessibility);
                tracing::info!(?appearance, "theme -> {name}, following the system");
                self.show_theme(theme);
                None
            }
            Err(error) => {
                tracing::warn!(?appearance, "theme {name:?} failed: {error:#}");
                Some(error)
            }
        };
        if let Some(loads) = self.configs.startup_loads.as_mut() {
            // When: startup_loads is still waiting, the first window reports this result instead.
            loads.theme = error;
            return;
        }
        self.set_theme_reload_error(error.as_ref());
        self.show_load_problems();
    }

    /// Load the theme `name` from where a config reload would.
    fn load_theme_file(&self, name: &str) -> anyhow::Result<Theme> {
        let assets = sonicterm_cfg::assets::asset_dir();
        let config = self.configs.runtime_config_path.as_deref();
        let path = super::config_apply::resolve_runtime_asset_path(
            name, "themes", config, &assets, "wezterm",
        )?;
        Theme::load_strict(&path)
    }

    /// Make `theme` the live one for this session and `choice` the setting it came from.
    pub(in crate::app) fn install_theme(&mut self, theme: Theme, choice: impl Into<ThemeChoice>) {
        self.config.theme = choice.into();
        self.show_theme(theme);
    }
}

#[cfg(test)]
#[path = "system_appearance_tests.rs"]
mod system_appearance_tests;
