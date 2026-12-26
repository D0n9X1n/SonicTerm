//! Platform-agnostic value types shared across SonicTerm crates.
//!
//! This crate carries only **data types** (cells, colors, positions, actions,
//! glyph keys, hyperlink ids). It deliberately has **no** runtime dependencies
//! on rendering, ptys, or windowing — any crate that just needs the value
//! shapes can depend on `sonicterm-types` without pulling in the engine.
//!
//! All previous import paths in `sonicterm-core` etc. continue to work via
//! `pub use` re-exports, so this is a zero-behavior-change move.

#![deny(missing_docs)]
#![warn(clippy::min_ident_chars)]

pub mod action;
pub mod captured_frame;
pub mod cell;
pub mod cluster_text;
pub mod color_overrides;
pub mod geom;
pub mod glyph_key;
pub mod hyperlink_id;
pub mod launch_request;
pub mod lifecycle;
pub mod mod_key;
pub mod open_script;
pub mod paste_encoding;
pub mod process_name;
pub mod resource;
pub mod script_draft;
pub mod shell_quote;
pub mod terminal_report;
pub mod traits;
pub mod window_key;

pub use action::{Action, BroadcastScope, Direction, ScrollAction};
pub use captured_frame::CapturedFrame;
pub use cell::{Cell, CellFlags, Color, FatAttributes, UnderlineStyle};
pub use cluster_text::ClusterText;
pub use color_overrides::{ColorOverrides, DynamicColor, Rgb};
pub use geom::{GeometryQuad, Pos};
pub use glyph_key::{GlyphKey, GlyphRasterVariant};
pub use hyperlink_id::HyperlinkId;
pub use launch_request::{
    printable_file_name, replace_control_characters, CommandLaunch, CwdSource, FileIdentity,
    LaunchOrigin, LaunchRequest, PaneExitStatus, TerminalLaunch,
};
pub use lifecycle::{
    CancelOutcome, CancelReason, IllegalTransition, LifecycleState, ReapAdmission, ReapResult,
};
pub use mod_key::ModKey;
pub use open_script::{OpenScriptRequest, OpenScriptResolveError};
pub use paste_encoding::{encode_payload, PasteRefusal, PasteTarget, UserPayload};
pub use process_name::normalize_proc_name;
pub use resource::{
    retained_hash_table_bytes, AdmissionRejection, BudgetDimension, BudgetError, BudgetScope,
    ClassCoverage, DeliveryReceipt, DisconnectReason, DropReason, GovernorLimits, OwnerKind,
    OwnerLimits, OwnerState, OwnerView, PaneSeamTerm, PressureOutcome, ProcessKind, ProcessView,
    ResizeOperation, ResourceAmount, ResourceClass, ResourceOwnerId, ResourceSnapshot, RetryToken,
    RetryWakeup,
};
pub use script_draft::{
    classify_shell, format_script_draft, shell_quote_powershell, DraftRejection, ShellDialect,
};
pub use shell_quote::shell_quote_posix;
pub use terminal_report::{
    indexed_rgb, theme_hex_rgb, ColorScheme, CursorRequest, CursorRequestShape,
};
pub use traits::{ClipboardBackend, FrameLike, PaintError, Painter, PtyTransport, WindowBackend};
pub use window_key::WindowKey;

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
