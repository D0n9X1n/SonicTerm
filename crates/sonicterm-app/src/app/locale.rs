//! UI message translation and live locale switching.

use super::*;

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
        self.i18n = select_translator(requested, self.locale_pinned);
        self.interaction.command_palette.set_locale(&self.i18n);
        if self.interaction.command_palette.is_open() {
            // Locale changes do not advance grid revisions, so wake the window hosting the palette.
            self.request_redraw_for_overlay(self.interaction.palette_attached_window);
        }
    }
}

/// Whether a new app pins its translator: in this crate's tests and wherever the `test-support`
/// feature is on (its integration tests and examples), the app serves exactly the configured
/// locale, English when empty, so neither `SONIC_LOCALE` nor the host's language changes the text
/// a test reads. A shipping build does not pin. Each app keeps its own copy, `locale_pinned`,
/// which every translator it builds follows.
pub(super) fn pin_locale_by_default() -> bool {
    #[cfg(test)]
    if let Some(pinned) = PIN_OVERRIDE.get() {
        // When: `PIN_OVERRIDE` holds a test's `pinned`, a new app is built as that build would.
        return pinned;
    }
    pins_locale(IS_TEST_BUILD)
}

/// Whether this is a test build: this crate's tests, or the `test-support` feature (its
/// integration tests and examples). The one place the pinning decision reads the build kind.
pub(super) const IS_TEST_BUILD: bool = cfg!(any(test, feature = "test-support"));

/// The pinning decision alone: a test build (`test_build`) pins its translator, and a shipping
/// build does not, so the shipping answer is testable without building one.
pub(super) const fn pins_locale(test_build: bool) -> bool {
    test_build
}

#[cfg(test)]
thread_local! {
    /// A test's choice of whether new apps on this thread pin their translator, to build one as
    /// a shipping build does.
    pub(super) static PIN_OVERRIDE: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// The translator for `requested` (empty: the OS default): pinned exactly when `pinned` (English
/// when empty), else the production translator.
pub(super) fn select_translator(requested: &str, pinned: bool) -> sonicterm_ui::i18n::I18n {
    if pinned {
        // When: `pinned` holds, the bundle is exactly `requested`, so the environment cannot
        // change test text.
        let tag = Some(requested).filter(|tag| !tag.is_empty()).unwrap_or("en");
        return sonicterm_ui::i18n::I18n::exactly(tag);
    }
    environment_translator(requested)
}

/// The production translator: `SONIC_LOCALE`, then the configured `requested`, then the OS.
pub(super) fn environment_translator(requested: &str) -> sonicterm_ui::i18n::I18n {
    sonicterm_ui::i18n::I18n::new(Some(requested).filter(|tag| !tag.is_empty()))
}

#[cfg(test)]
#[path = "locale_tests.rs"]
mod locale_tests;
