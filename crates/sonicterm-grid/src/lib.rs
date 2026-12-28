//! sonicterm-grid — terminal grid model + hyperlink registry.

#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(clippy::min_ident_chars)]

pub mod grid;
mod history;
pub mod hyperlink;
pub mod line;

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
