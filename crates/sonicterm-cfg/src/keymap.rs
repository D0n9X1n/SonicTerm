//! Keymap: parsed binding table.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

// Value types (Action, Direction, ScrollAction) live in `sonicterm-types` so any
// crate can match on an Action without pulling in toml/notify/etc. Re-exported
// for source compatibility: every existing
// `use sonicterm_cfg::keymap::{Action, Direction, ScrollAction}` keeps compiling.
pub use sonicterm_types::{Action, BroadcastScope, Direction, ScrollAction, TypedText};

/// Platform-specific bundled default keymap name used to seed the editable
/// user keymap file.
pub const fn platform_default_keymap_name() -> &'static str {
    if cfg!(target_os = "windows") {
        // When: target_os is windows, so the seeded user keymap carries the
        // Windows binding set.
        "sonicterm-windows"
    } else if cfg!(target_os = "macos") {
        // When: target_os is macos, so the seeded user keymap carries the
        // Apple binding set.
        "sonicterm-macos"
    } else {
        // When: cfg matched neither Windows nor Apple, so the Linux binding
        // set is the remaining default.
        "sonicterm-linux"
    }
}

/// Default user keymap path under `~/.sonicterm/keymaps/`.
pub fn default_user_keymap_path() -> Option<std::path::PathBuf> {
    let base = crate::config::default_config_dir()?;
    Some(base.join("keymaps").join(format!("{}.toml", platform_default_keymap_name())))
}

/// Ensure the editable user keymap exists, seeding it from the bundled
/// platform default if necessary.
pub fn ensure_user_keymap_file(path: &Path) -> Result<()> {
    if path.exists() {
        // When: path already exists, so seeding is skipped and the user's own
        // edits survive.
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {parent:?}"))?;
    }
    let default_text = Keymap::bundled_default_text();
    std::fs::write(path, default_text).with_context(|| format!("write {path:?}"))
}

/// Open `path` in the OS default editor/application.
///
/// The path goes to the shell API as one string. No command interpreter reads it, so `&` and `%`
/// in a profile directory's name stay part of the name.
#[cfg(target_os = "windows")]
pub fn open_in_default_app(path: &Path) -> Result<()> {
    crate::url_open::open_path(path).with_context(|| format!("open {path:?}"))
}

/// Open `path` in the OS default editor/application.
#[cfg(target_os = "macos")]
pub fn open_in_default_app(path: &Path) -> Result<()> {
    crate::detached_spawn::spawn_detached(std::process::Command::new("open").arg(path))
        .with_context(|| format!("open {path:?}"))?;
    Ok(())
}

/// Open `path` in the OS default editor/application.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn open_in_default_app(path: &Path) -> Result<()> {
    crate::detached_spawn::spawn_detached(std::process::Command::new("xdg-open").arg(path))
        .with_context(|| format!("open {path:?}"))?;
    Ok(())
}

/// Ensure and open the platform user keymap file.
pub fn open_user_keymap_file() -> Result<std::path::PathBuf> {
    let path = default_user_keymap_path().ok_or_else(|| anyhow::anyhow!("no user keymap path"))?;
    ensure_user_keymap_file(&path)?;
    open_in_default_app(&path)?;
    Ok(path)
}

impl<'de> Deserialize<'de> for ActionWrapper {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Accept either bare string `action = "new_tab"` or table `action = { ... }`
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Bare(String),
            Typed(Action),
        }
        match Either::deserialize(deserializer)? {
            Either::Typed(action) => Ok(ActionWrapper(action)),
            Either::Bare(name) => {
                let action: Action =
                    serde_plain::from_str(&name).map_err(serde::de::Error::custom)?;
                Ok(ActionWrapper(action))
            }
        }
    }
}

/// Newtype so we can write a custom deserializer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionWrapper(pub Action);

/// Read a chord in lower case, so each key press compares it as it is.
fn lowercase_keys<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let mut keys = String::deserialize(deserializer)?;
    keys.make_ascii_lowercase();
    Ok(keys)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
/// A single key binding: keystroke string → action.
pub struct Binding {
    /// Keystroke specification in lower case, e.g. `"super+t"`; loading lowercases it once.
    #[serde(deserialize_with = "lowercase_keys")]
    pub keys: String,
    /// Action to dispatch when the keystroke fires.
    pub action: ActionWrapper,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
/// A loaded keymap document.
pub struct Keymap {
    /// Metadata block (`[meta]` in the TOML).
    pub meta: Meta,
    /// All `[[binding]]` entries.
    #[serde(default, rename = "binding")]
    pub bindings: Vec<Binding>,
}

/// Intermediate keymap shape used by [`Keymap::parse_resilient`].
///
/// Identical to [`Keymap`] except each binding's `action` stays an
/// unresolved [`toml::Value`], so the structural parse of the whole
/// document never fails on a single unknown/removed action variant. Each
/// action is resolved (and individually skipped on failure) in a second
/// pass.
#[derive(Debug, Clone, Deserialize)]
struct RawKeymap {
    meta: Meta,
    #[serde(default, rename = "binding")]
    binding: Vec<RawBinding>,
}

/// One binding with its action left unresolved, at its place in the text. See [`RawKeymap`].
#[derive(Debug, Clone, Deserialize)]
struct RawBinding {
    #[serde(deserialize_with = "lowercase_keys")]
    keys: String,
    action: toml::Spanned<toml::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
/// Keymap metadata block.
pub struct Meta {
    /// Keymap name.
    pub name: String,
    /// Keymap schema version.
    pub version: String,
}

/// What a binding left out of the keymap tells the user; the action's own text is not repeated.
const SKIPPED_BINDING: &str = "this binding is left out: its action is unknown or incomplete";

/// True when `keymap` is an explicit filesystem path rather than a logical name.
///
/// Drive-letter and separator shapes are recognized on every host so a portable
/// config classifies identically cross-platform. Only a case-insensitive `.toml`
/// suffix makes an extension a path, keeping names such as `sonicterm-v1.2` logical.
fn keymap_looks_like_path(keymap: &str) -> bool {
    let bytes = keymap.as_bytes();
    Path::new(keymap).is_absolute()
        || keymap.contains(['/', '\\'])
        || bytes.get(1) == Some(&b':') && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        || keymap.to_ascii_lowercase().ends_with(".toml")
}

impl Keymap {
    /// Resolve a keymap name or path, creating the portable `user` alias if needed.
    ///
    /// Resolution order:
    /// 1. `user`: the editable platform-default keymap under the user config dir,
    /// 2. explicit path: absolute, separator-bearing, drive-qualified, or `.toml`,
    /// 3. user config dir: `<config-dir>/keymaps/<keymap>.toml`,
    /// 4. bundled assets: `<asset-dir>/keymaps/<keymap>.toml`.
    pub fn resolve_path(keymap: &str, asset_dir: &Path) -> Result<PathBuf> {
        Self::resolve_path_with(keymap, asset_dir, crate::config::default_config_dir().as_deref())
    }

    fn resolve_path_with(
        keymap: &str,
        asset_dir: &Path,
        user_config_dir: Option<&Path>,
    ) -> Result<PathBuf> {
        if keymap == "user" {
            // When: `keymap == "user"`, resolve the portable alias to this
            // host's editable platform-default file and create it if absent.
            let config_dir = user_config_dir
                .ok_or_else(|| anyhow::anyhow!("no user config directory for keymap alias"))?;
            let path =
                config_dir.join("keymaps").join(format!("{}.toml", platform_default_keymap_name()));
            ensure_user_keymap_file(&path)
                .with_context(|| format!("seed user keymap alias at {}", path.display()))?;
            return Ok(path);
        }

        let raw = Path::new(keymap);
        if keymap_looks_like_path(keymap) {
            // When: `keymap_looks_like_path(keymap)` is true, preserve the
            // explicit path and its process-CWD anchor when relative.
            return Ok(raw.to_path_buf());
        }
        if let Some(user) = user_config_dir
            .map(|dir| dir.join("keymaps").join(format!("{keymap}.toml")))
            .filter(|path| path.exists())
        {
            // When: the user keymap exists, it overrides the bundled file with
            // the same logical name.
            return Ok(user);
        }
        Ok(asset_dir.join("keymaps").join(format!("{keymap}.toml")))
    }

    /// Strict load from a keymap name or path using [`Self::resolve_path`].
    pub fn load_name_or_path(keymap: &str, asset_dir: &Path) -> Result<Self> {
        let path = Self::resolve_path(keymap, asset_dir)?;
        Self::load_strict(&path)
    }

    /// Infallible name/path loader that falls back to the bundled platform default and also
    /// returns the strict load's error, so startup can report its fallback without reading the
    /// file again.
    pub fn load_name_reporting(keymap: &str, asset_dir: &Path) -> (Self, Option<anyhow::Error>) {
        // A failed load runs startup on the platform defaults and keeps the error to show; a
        // binding that was left out is an error to show too, beside the bindings that loaded.
        match Self::resolve_path(keymap, asset_dir).and_then(|path| Self::load_reporting(&path)) {
            Ok(loaded) => loaded,
            Err(error) => {
                tracing::warn!(
                    target: "sonicterm-cfg",
                    "keymap {keymap:?} failed: {error:#}; falling back to platform defaults"
                );
                (Self::default(), Some(error))
            }
        }
    }

    /// Load a keymap from a TOML file at `path`, resiliently.
    ///
    /// The parse is per-binding: each binding whose action cannot be resolved
    /// is skipped with a `WARN` that names the offending `keys`, and the
    /// remaining bindings are kept, so one unknown action variant never
    /// discards the user's other customizations. `Err` is returned only for a
    /// *structural* problem (invalid TOML, missing `[meta]`), which is the case
    /// that warrants [`Self::load_or_default`]'s bundled-default fallback.
    pub fn load_strict(path: &Path) -> Result<Self> {
        Self::load_reporting(path).map(|(keymap, _)| keymap)
    }

    /// Same as [`Self::load_strict`], also returning an error that names the first binding left
    /// out because its action does not load, so the mistake can be shown.
    pub fn load_reporting(path: &Path) -> Result<(Self, Option<anyhow::Error>)> {
        let text = crate::file_problem::read_file(path)?;
        Ok(Self::resolve_bindings(crate::file_problem::parse_file(&text, path)?, &text, path))
    }

    /// Parse keymap TOML, dropping (with a warning) only the bindings whose
    /// action fails to resolve, instead of failing the whole document.
    ///
    /// `source` is a human label used in warnings/errors (typically the
    /// quoted path). Returns `Err` only for structural TOML errors — a bad
    /// action in one binding never poisons the others. Performs no filesystem
    /// access, so it is unit-testable on literal document text.
    pub fn parse_resilient(text: &str, source: &str) -> Result<Self> {
        let path = Path::new(source);
        let raw = crate::file_problem::parse_file(text, path)?;
        Ok(Self::resolve_bindings(raw, text, path).0)
    }

    /// Resolve each action of the parsed `raw` document on its own, reusing the `ActionWrapper`
    /// deserializer (string or table form), so one bad action never fails the others. The error
    /// returned beside the keymap names the first binding left out.
    fn resolve_bindings(raw: RawKeymap, text: &str, path: &Path) -> (Self, Option<anyhow::Error>) {
        let mut bindings = Vec::with_capacity(raw.binding.len());
        let mut skipped = None;
        for RawBinding { keys, action } in raw.binding {
            let line = crate::file_problem::line_at(text, action.span().start);
            let resolved: std::result::Result<ActionWrapper, toml::de::Error> =
                action.into_inner().try_into();
            match resolved {
                Ok(action) => bindings.push(Binding { keys, action }),
                Err(error) => {
                    tracing::warn!(
                        target: "sonicterm-cfg",
                        "skipping keymap binding keys={keys:?} in {path:?}, line {line}: {error}",
                    );
                    skipped.get_or_insert_with(|| {
                        let step = crate::file_problem::LoadStep::new("parse", path, Some(line));
                        anyhow::anyhow!(SKIPPED_BINDING).context(step)
                    });
                }
            }
        }
        (Keymap { meta: raw.meta, bindings }, skipped)
    }

    /// Infallible loader. On any error, logs a warning at
    /// `target = "sonicterm-cfg"` and returns [`Self::default`].
    pub fn load_or_default(path: &Path) -> Self {
        match Self::load_strict(path) {
            Ok(keymap) => keymap,
            Err(error) => {
                tracing::warn!(
                    target: "sonicterm-cfg",
                    "keymap TOML parse failed at {}: {error}; falling back to defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Bundled default keymap, embedded at compile time and used by
    /// [`Self::load_or_default`] as the infallible fallback. On Windows we
    /// embed the windows-specific defaults; everywhere else the unix map.
    pub fn bundled_default() -> Self {
        toml::from_str(Self::bundled_default_text()).expect("bundled keymap must parse")
    }

    fn bundled_default_text() -> &'static str {
        if cfg!(target_os = "windows") {
            // When: target_os is windows, so the Windows defaults are embedded
            // at compile time.
            include_str!("../../../assets/keymaps/sonicterm-windows.toml")
        } else if cfg!(target_os = "macos") {
            // When: target_os is macos, so the Apple defaults are embedded at
            // compile time.
            include_str!("../../../assets/keymaps/sonicterm-macos.toml")
        } else {
            // When: cfg matched neither Windows nor Apple, so the Linux
            // defaults are embedded at compile time.
            include_str!("../../../assets/keymaps/sonicterm-linux.toml")
        }
    }

    /// Look up the first action bound to `keys`, in any letter case. The bindings are in lower
    /// case since they loaded, so only `keys` is lowercased here. Returns `None` if no binding
    /// matches.
    pub fn lookup(&self, keys: &str) -> Option<&Action> {
        let needle = keys.to_ascii_lowercase();
        self.bindings.iter().find(|binding| binding.keys == needle).map(|binding| &binding.action.0)
    }
}

impl Default for Keymap {
    fn default() -> Self {
        Self::bundled_default()
    }
}

#[cfg(test)]
#[path = "keymap_tests.rs"]
mod keymap_tests;
