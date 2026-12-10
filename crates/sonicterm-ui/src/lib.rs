//! sonicterm-ui — pure-data UI state and layout for SonicTerm Terminal.
//!
//! This crate carries only *state* and *layout* — no
//! winit, no wgpu, no glyphon. The render layer in `sonicterm-shared` /
//! `sonicterm-gpu` consumes these types to produce draw commands.
//!
//! `sonicterm-shared` re-exports every module here, so existing imports
//! of the form `use sonicterm_ui::tabs::TabBar;` continue to work.
//!
//! ## Deviations from the pure-UI-state rule
//!
//! - `menu.rs` stays in `sonicterm-shared` (transitively depends on
//!   `winit` via `menubar_bridge`).
//! - `sonicterm-grid` is added as a third dep (alongside `sonicterm-types`
//!   and `sonicterm-cfg`) because `selection` and `search` need
//!   `Grid`/`Cell`/`CellFlags`. `sonicterm-grid` is itself pure data
//!   with no GPU/windowing deps, so the "pure UI state" invariant
//!   is preserved.
//! - `ime.rs` is moved here too (the plan didn't list it explicitly,
//!   but it has zero external deps and `overlays.rs` requires it).

// TODO: add per-item docs and switch to #![deny(missing_docs)].
#![allow(missing_docs)]
#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(clippy::min_ident_chars)]

pub mod broadcast;
pub mod command_label;
pub mod command_palette;
pub mod copy_mode;
pub mod cursor;
pub mod drag_chip;
pub mod i18n;
pub mod ime;
pub mod overlays;
pub mod pane;
pub mod scrollbar;
pub mod search;
pub mod selection;
pub mod status_line;
pub mod tab_icons;
pub mod tab_spans;
pub mod tab_title;
pub mod tabbar_view;
pub mod tabs;
pub mod text_edit;
pub mod ui_tokens;
pub mod window_band;

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
