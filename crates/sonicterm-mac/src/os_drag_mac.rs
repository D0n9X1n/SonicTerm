//! macOS implementation of [`sonicterm_app::os_drag::OsDragSink`].
//!
//! ## What this does on real hardware
//!
//! When `sonicterm-app` detects a tab tear-out whose cursor has left every
//! SonicTerm window, it calls [`MacOsDragSink::begin_drag`] with a serialized
//! [`TabPayload`]. We write the JSON to the dedicated handoff pasteboard
//! ([`crate::tab_pasteboard`]), never to the general one, which is the user's
//! clipboard.
//!
//! A `SonicTerm.app` process that starts soon after may consume the payload, once, at
//! startup, and spawn a fresh tab with the captured cwd/cmd/env/history. A running
//! process never reads it. Publishing is not receiver
//! acknowledgement, so the sink returns `NotAcknowledged` and the source keeps
//! its live tab; the app then falls back to the normal in-process tear-out path.
//!
//! ## Why not a full `NSDragging` session
//!
//! `NSDraggingSession` requires the source `NSWindow` / `NSView` to
//! emit `beginDraggingSessionWithItems:event:source:` from a
//! mouse-event handler the AppKit run loop directly invoked. winit intercepts
//! mouse events at the `NSWindow` level and re-emits them through its own
//! delegate, which means by the time `sonicterm-app` decides to start a drag,
//! AppKit no longer considers the current
//! event a drag-eligible mouse-down. Workarounds (re-injecting an
//! `NSEvent`, swizzling winit's delegate) are large and fragile.
//!
//! The current path is pasteboard publication only: it provides no live cursor
//! capture, no native drag preview, and no positive adoption acknowledgement.
//! A true native drag session requires a future AppKit/winit integration seam.
//
// FUTURE: implement true NSDraggingSession once we either (a) write
// our own NSView atop CAMetalLayer and bypass winit's view, or (b)
// upstream a winit hook that exposes the live NSEvent to user code.

#![cfg(target_os = "macos")]

use std::sync::Arc;

use sonicterm_app::os_drag::{DragAck, OsDragSink, TabPayload};

/// Sink that posts dragged-tab payloads to the macOS tab handoff pasteboard.
pub struct MacOsDragSink;

impl MacOsDragSink {
    /// Build the sink as an `Arc<dyn OsDragSink>` ready to pass to
    /// `MacShell::with_os_drag_sink`.
    pub fn arc() -> Arc<dyn OsDragSink> {
        Arc::new(MacOsDragSink)
    }
}

impl OsDragSink for MacOsDragSink {
    fn begin_drag(&self, payload: &TabPayload) -> DragAck {
        let json = match payload.to_json() {
            Ok(serialized) => serialized,
            Err(error) => {
                // When: payload serialization fails, keep the source tab because no receiver can adopt malformed data.
                tracing::error!(e = ?error, "os_drag_mac: payload serialization failed");
                return DragAck::NotAcknowledged;
            }
        };
        if crate::tab_pasteboard::publish(&json) {
            tracing::info!(
                tab = %payload.tab_title,
                bytes = json.len(),
                "os_drag_mac: payload written to the handoff pasteboard"
            );
        } else {
            // When: publish returns false, publication failed and the source remains authoritative.
            tracing::warn!("os_drag_mac: the handoff pasteboard refused the payload");
        }
        // A pasteboard write is publication, not receiver acknowledgement;
        // keep the source tab alive until a receiver explicitly adopts it.
        DragAck::NotAcknowledged
    }
}
