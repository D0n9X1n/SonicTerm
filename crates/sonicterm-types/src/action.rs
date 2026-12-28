//! Bindable action enum + supporting direction/scroll types.
//!
//! These are the value shapes that flow from a parsed keymap into the app's
//! dispatcher. The loader/parser (`Keymap`, `Binding`, `Meta`) lives in
//! `sonicterm-cfg::keymap` because it pulls in `toml` + filesystem; the value
//! types live here so any crate can match on an `Action` without that
//! dependency.

use serde::{Deserialize, Serialize};

/// Direction for split/focus actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Leftward.
    Left,
    /// Rightward.
    Right,
    /// Upward.
    Up,
    /// Downward.
    Down,
}

/// Broadcast input target scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BroadcastScope {
    /// Broadcast only to panes in the active tab.
    Tab,
    /// Broadcast to panes in every tab.
    AllTabs,
}

/// Scroll target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollAction {
    /// Scroll up by one line.
    LineUp,
    /// Scroll down by one line.
    LineDown,
    /// Scroll up by one page.
    PageUp,
    /// Scroll down by one page.
    PageDown,
    /// Jump to the top of scrollback.
    ToTop,
    /// Jump to the bottom (current screen).
    ToBottom,
}

impl ScrollAction {
    /// The variant's name, which the palette's display names and the agent tools both show.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::LineUp => "LineUp",
            Self::LineDown => "LineDown",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::ToTop => "ToTop",
            Self::ToBottom => "ToBottom",
        }
    }
}

/// Text a binding types into the active pane, with its escapes already resolved by TOML. `Debug`
/// shows only the length: a snippet can hold a secret, and actions are written to debug logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TypedText(pub String);

impl std::fmt::Debug for TypedText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "TypedText({} bytes)", self.0.len())
    }
}

/// All actions a binding may trigger. The renaming makes the TOML pretty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    // Tabs
    /// Open a new tab.
    NewTab,
    /// Close the active tab.
    CloseTab,
    /// Activate the next tab.
    NextTab,
    /// Activate the previous tab.
    PrevTab,
    /// Activate the tab at the given zero-based index.
    ActivateTab(usize),
    /// Activate the last (rightmost) tab.
    ActivateLastTab,

    // Splits
    /// Split the active pane to the right.
    SplitRight,
    /// Split the active pane downward.
    SplitDown,
    /// Close the active pane.
    ClosePane,
    /// Context-aware close: if the active tab has more than one pane, close
    /// the active pane; otherwise close the active tab. iTerm2/wezterm-style
    /// Cmd+W semantic.
    CloseActivePaneOrTab,
    /// Temporarily make the active pane fill the tab area.
    TogglePaneZoom,
    /// Toggle broadcast input from the active pane to other panes.
    ToggleBroadcast {
        /// Which panes should receive mirrored input.
        scope: BroadcastScope,
    },
    /// Move focus to the pane in the given direction.
    FocusPane(Direction),
    /// Nudge the active split divider left.
    ResizePaneLeft,
    /// Nudge the active split divider right.
    ResizePaneRight,
    /// Nudge the active split divider up.
    ResizePaneUp,
    /// Nudge the active split divider down.
    ResizePaneDown,
    /// Resize the active pane.
    ResizePane {
        /// Direction to resize toward.
        dir: Direction,
        /// Number of cells to grow/shrink by.
        amount: u16,
    },

    // Clipboard
    /// Copy current selection to the system clipboard.
    CopyToClipboard,
    /// Enter keyboard-driven copy mode.
    EnterCopyMode,
    /// Enter URL quick-select hint mode.
    EnterQuickSelect,
    /// Paste from the system clipboard into the active pane.
    PasteFromClipboard,
    /// Type a fixed text into the active pane, as if the user typed it.
    SendText(TypedText),

    // Font
    /// Increase the configured font size by one step.
    IncreaseFontSize,
    /// Decrease the configured font size by one step.
    DecreaseFontSize,
    /// Reset the font size to the configured default.
    ResetFontSize,
    /// Make monochrome text heavier by one `weight_scale` step.
    IncreaseFontWeight,
    /// Make monochrome text lighter by one `weight_scale` step.
    DecreaseFontWeight,
    /// Reset monochrome-text weight to the configured `weight_scale`.
    ResetFontWeight,
    /// Persist the current font size and weight without persisting the session theme.
    SaveCurrentSettings,
    /// List the installed monospace families in the palette and switch the font family live.
    ChooseFontFamily,
    /// List the bundled and user themes in the palette and switch the theme live.
    ChooseTheme,

    /// Apply a theme by name for the current session.
    /// Bound from the View → Theme submenu in the macOS menubar.
    ApplyTheme(String),

    // UI chrome
    /// Toggle visibility of the tab bar.
    ToggleTabBar,
    /// Toggle the status line strip between the panes and the tab bar.
    ToggleStatusLine,
    /// Toggle hiding of sensitive status line content (screen sharing).
    ToggleStatusLineSensitive,
    /// Let a mouse press on a status line segment, or on the window name in the titlebar band,
    /// run its click, or stop it; the new value is written to the config file.
    ToggleStatusLineClicks,
    /// Switch every terminal window between the integrated titlebar and the system titlebar for
    /// this session (macOS; Windows and Linux keep theirs).
    ToggleIntegratedTitlebar,
    /// Move the status line to the top edge for this session.
    StatusLinePositionTop,
    /// Move the status line to the bottom edge for this session.
    StatusLinePositionBottom,
    /// Make the status line text 0.05 larger, up to 1.0 of the terminal font size.
    IncreaseStatusLineFontScale,
    /// Make the status line text 0.05 smaller, down to 0.3 of the terminal font size.
    DecreaseStatusLineFontScale,
    /// Return the status line text to 0.8 of the terminal font size.
    ResetStatusLineFontScale,
    /// Open the status line checklist to choose segments for this session.
    ChooseStatusLineSegments,
    /// Move keyboard focus to the status line, so its segments can be read and activated.
    FocusStatusLine,
    /// Rename the active tab title body.
    RenameTab,
    /// Pick a custom accent color for the active tab.
    UpdateTabColor,

    // Window
    /// Edit the originating window's custom native title without changing terminal state.
    RenameWindow,
    /// Open a new top-level window.
    NewWindow,
    /// Move the active tab into a new top-level window.
    MoveTabToNewWindow,
    /// Toggle fullscreen on the active window.
    ToggleFullscreen,
    /// Quit the whole application. When triggered from the keyboard this is
    /// gated behind a hold (see the app-level quit-hold state machine): a
    /// single press surfaces a red "hold to quit" prompt and only a sustained
    /// hold actually exits. Menu/explicit invocations quit immediately.
    QuitApp,

    // Search / palette
    /// Open the in-pane search overlay.
    OpenSearch,
    /// Open the command palette overlay.
    OpenCommandPalette,
    /// Open the editable user config TOML file in the OS default editor.
    EditConfigFile,
    /// Open the editable user keymap TOML file in the OS default editor.
    OpenKeymapFile,
    /// Check whether a newer SonicTerm release is available.
    CheckForUpdates,

    /// Scroll the active pane.
    Scroll(ScrollAction),
    /// Drop the active pane's scrollback history and keep its screen.
    ClearScrollback,

    // Shell integration (OSC 133)
    /// Jump to the previous shell prompt (OSC 133 mark).
    ScrollToPrevPrompt,
    /// Jump to the next shell prompt (OSC 133 mark).
    ScrollToNextPrompt,

    /// Reload the user configuration file from disk.
    ReloadConfig,

    // Diagnostics
    /// Open the Memory Usage report window, or focus and refresh it when it is already open.
    ShowMemoryUsage,
    /// Copy the whole Memory Usage report text to the clipboard.
    CopyMemoryReport,
    /// Open the About window, or focus and refresh it when it is already open.
    ShowAbout,
    /// Open the Agents palette page: the connected MCP agents, each of which can be disconnected
    /// after a confirmation.
    ShowAgents,

    // System integration
    /// Show the file and link handlers SonicTerm can claim, and change them only after
    /// the user chooses Apply. Nothing else changes a system default.
    SetDefaultHandlers,
}

#[cfg(test)]
#[path = "action_tests.rs"]
mod action_tests;
