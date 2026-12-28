//! sonicterm-ui — pure-data UI state and layout for SonicTerm Terminal.
//!
//! This crate carries only *state* and *layout* — no
//! winit and no wgpu. `sonicterm-gpu` consumes these types to produce draw
//! commands.
//!
//! `selection` and `search` read `Grid`, `Cell` and `CellFlags` from
//! `sonicterm-grid`, which is itself pure data with no GPU or windowing
//! dependencies.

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
mod quick_select;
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
