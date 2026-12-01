//! UI message translation and live locale switching.

use super::*;
use sonicterm_ui::i18n::I18n;

/// Whether the App's translator ignores `SONIC_LOCALE` and the OS locale: only in this crate's unit
/// tests and in test builds (`test-support`: integration tests, examples and the platform crates'
/// tests), which assert text and must read the same on every developer machine. Release binaries
/// never enable `test-support`, so they keep the documented order.
const PINS_LOCALE: bool = cfg!(any(test, feature = "test-support"));

/// The translator for configured locale `requested` (`""` means automatic). Without `pins` it
/// negotiates `SONIC_LOCALE`, then `requested`, then the OS locale; with `pins` it serves exactly
/// `requested`, or English when that is empty.
pub(super) fn translator_for(requested: &str, pins: bool) -> I18n {
    if pins {
        // When: `pins` is set (a unit-test build), the process override and the OS are ignored.
        return I18n::exactly(if requested.is_empty() { "en" } else { requested });
    }
    I18n::new((!requested.is_empty()).then_some(requested))
}

/// The App's translator for configured locale `requested`, as this build chooses it.
pub(super) fn app_translator(requested: &str) -> I18n {
    translator_for(requested, PINS_LOCALE)
}

impl App {
    /// Translate a UI message id. See [`sonicterm_ui::i18n::I18n::translate`].
    /// Returns the key itself if no bundle (active or English fallback) has
    /// it, so the UI never renders an empty label.
    pub fn translate(&self, key: &str) -> String {
        self.i18n.translate(key)
    }

    /// Translate with `{ $name }` arguments. See
    /// [`sonicterm_ui::i18n::I18n::t_args`].
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.i18n.t_args(key, Some(args))
    }

    /// Currently active locale tag (e.g. `"en"`, `"zh-CN"`).
    pub fn locale(&self) -> String {
        self.i18n.locale()
    }

    /// Live-apply a new locale. Persists the choice to `self.config.locale`.
    /// Pass `""` to mean "auto-detect from OS locale".
    pub fn set_locale(&mut self, requested: &str) {
        self.interaction.palette_pointer_capture = None;
        self.config.locale = requested.to_string();
        self.i18n = app_translator(requested);
        self.interaction.command_palette.set_locale(&self.i18n);
        if self.interaction.command_palette.is_open() {
            // Locale changes do not advance grid revisions, so wake the window hosting the palette.
            self.request_redraw_for_overlay(self.interaction.palette_attached_window);
        }
    }
}

#[cfg(test)]
#[path = "locale_tests.rs"]
mod locale_tests;
