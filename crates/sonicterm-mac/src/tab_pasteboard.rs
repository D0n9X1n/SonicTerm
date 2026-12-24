//! The pasteboard a dragged tab is handed over on.
//!
//! Both publishers ([`crate::os_drag_mac`] and [`crate::tab_drag_os`]) and the one startup reader
//! share a pasteboard named for this purpose. The general pasteboard is the user's clipboard, so a
//! drag must never write, read or clear it. A named pasteboard is visible to every process in the
//! login session, which is what lets a newly started SonicTerm read what another one published.
//!
//! No copy ever replaces what a named pasteboard holds, so each payload carries its publication
//! time and is adopted only within [`HANDOFF_LIFETIME`]. A later launch discards it instead of
//! opening a tab for a drag that ended long before.

#![cfg(target_os = "macos")]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use objc2::rc::Retained;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::{NSArray, NSString};
use sonicterm_app::os_drag::{TabPayload, PASTEBOARD_TYPE};

/// The pasteboard's name, the same in every SonicTerm process.
const HANDOFF_PASTEBOARD_NAME: &str = "com.sonic-terminal.tab-handoff";

/// The type holding the publication time, in decimal milliseconds since the Unix epoch.
const PUBLISHED_AT_TYPE: &str = "com.sonic-terminal.tab.published-at";

/// How long after its publication a starting process may still adopt a payload.
const HANDOFF_LIFETIME: Duration = Duration::from_secs(60);

/// Publish `json` as the pending tab payload, replacing an older one; false when AppKit refuses.
pub(crate) fn publish(json: &str) -> bool {
    publish_on(&handoff_pasteboard(), json, SystemTime::now())
}

/// Take the pending payload, if a SonicTerm process published a valid one recently enough.
///
/// Read once at process startup. A valid payload is cleared whether it is adopted or too old. A
/// malformed one is left in place, because this process cannot tell what wrote it.
pub(crate) fn take_pending() -> Option<TabPayload> {
    take_from(&handoff_pasteboard(), SystemTime::now())
}

fn handoff_pasteboard() -> Retained<NSPasteboard> {
    #[cfg(not(test))]
    let name = HANDOFF_PASTEBOARD_NAME.to_owned();
    // A test process uses its own board, so it neither takes nor replaces a user's pending tab.
    #[cfg(test)]
    let name = format!("{HANDOFF_PASTEBOARD_NAME}.test-{}", std::process::id());
    NSPasteboard::pasteboardWithName(&NSString::from_str(&name))
}

fn publish_on(pasteboard: &NSPasteboard, json: &str, now: SystemTime) -> bool {
    let payload_type = NSString::from_str(PASTEBOARD_TYPE);
    let published_at_type = NSString::from_str(PUBLISHED_AT_TYPE);
    let types: Retained<NSArray<NSString>> =
        NSArray::from_retained_slice(&[payload_type.clone(), published_at_type.clone()]);
    let _ =
        // SAFETY: the retained pasteboard and types outlive this synchronous declaration; owner is intentionally nil.
        unsafe { pasteboard.declareTypes_owner(&types, None) };
    let published_at = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().to_string();
    pasteboard.setString_forType(&NSString::from_str(&published_at), &published_at_type)
        && pasteboard.setString_forType(&NSString::from_str(json), &payload_type)
}

fn take_from(pasteboard: &NSPasteboard, now: SystemTime) -> Option<TabPayload> {
    let json = pasteboard.stringForType(&NSString::from_str(PASTEBOARD_TYPE))?.to_string();
    let payload = match TabPayload::from_json(&json) {
        Ok(payload) => payload,
        Err(error) => {
            // When: from_json returns error, leave the data for whoever wrote it.
            tracing::warn!(e = ?error, "tab handoff payload malformed; ignoring (and NOT clearing)");
            return None;
        }
    };
    let published_at = pasteboard
        .stringForType(&NSString::from_str(PUBLISHED_AT_TYPE))
        .and_then(|text| text.to_string().parse::<u64>().ok())
        .map(|millis| UNIX_EPOCH + Duration::from_millis(millis));
    let _ = pasteboard.clearContents();
    let age = published_at.and_then(|published_at| now.duration_since(published_at).ok());
    if !age.is_some_and(|age| age <= HANDOFF_LIFETIME) {
        // When: age is unknown, negative or past HANDOFF_LIFETIME, the drag it came from is over.
        tracing::info!("tab handoff payload expired; discarded");
        return None;
    }
    Some(payload)
}

#[cfg(test)]
#[path = "tab_pasteboard_tests.rs"]
mod tab_pasteboard_tests;
