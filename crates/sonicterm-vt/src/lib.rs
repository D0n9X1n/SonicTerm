//! sonicterm-vt — VT/ANSI parser for SonicTerm Terminal.
//!
//! Depends on `sonicterm-grid` for the `Grid` mutated by the `Performer`.

#![deny(missing_docs)]
#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(clippy::min_ident_chars)]

pub mod vt;

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
