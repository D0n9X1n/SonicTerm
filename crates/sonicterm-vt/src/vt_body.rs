//! Taking the inside of a long OSC, APC or Sixel string as slices.
//!
//! Only a few bytes can end such a string or change how the rest is read. Everything before the next
//! one is payload, so it is moved at once. The byte paths own those few bytes, every limit's first
//! byte past it, and short control sections, so where a string is cut never changes what it does.

use super::vt_kitty_stream::{KittyTransfer, ScratchPhase};
use super::*;

/// The bytes that end or cancel any OSC: BEL, CAN, SUB and ESC.
const OSC_STOPS: [u8; 4] = [0x07, 0x18, 0x1a, 0x1b];
/// The bytes that end or cancel a Kitty APC: CAN, SUB, ESC and C1 ST.
const APC_STOPS: [u8; 4] = [0x18, 0x1a, 0x1b, 0x9c];
/// [`OSC_STOPS`] and C1 ST, which ends an image in an OSC. Text in one may hold that byte.
const IMAGE_STOPS: [u8; 5] = [0x07, 0x18, 0x1a, 0x1b, 0x9c];

/// How many bytes at the start of `bytes` are none of `stops`.
fn length_before<const COUNT: usize>(bytes: &[u8], stops: [u8; COUNT]) -> usize {
    let plain = |byte: &u8| stops.iter().fold(true, |all, stop| all & (byte != stop));
    let mut length = 0;
    // Whole blocks are checked without a branch per byte, which the compiler can vectorize.
    for block in bytes.as_chunks::<32>().0 {
        if !block.iter().fold(true, |all, byte| all & plain(byte)) {
            // When: `block` holds a stop, the scan below finds which byte it is.
            break;
        }
        length += block.len();
    }
    let rest = &bytes[length..];
    length + rest.iter().position(|byte| !plain(byte)).unwrap_or(rest.len())
}

/// How many bytes at the start of `bytes` are printable or part of a character, which vte only stores.
fn length_of_text(bytes: &[u8]) -> usize {
    let mut length = 0;
    for block in bytes.as_chunks::<32>().0 {
        if !block.iter().fold(true, |all, byte| all & (*byte >= 0x20)) {
            // When: `block` holds a control, the scan below finds which byte it is.
            break;
        }
        length += block.len();
    }
    let rest = &bytes[length..];
    length + rest.iter().position(|byte| *byte < 0x20).unwrap_or(rest.len())
}

impl Parser {
    /// Take payload of the string that is open from the start of `bytes`, and return how much. Zero
    /// leaves the first byte to the byte paths.
    pub(super) fn consume_body(&mut self, bytes: &[u8]) -> usize {
        #[cfg(test)]
        if vt_body_tests::BYTE_PATHS_ONLY.get() {
            // When: BYTE_PATHS_ONLY is set, a test wants the byte paths as its reference.
            return 0;
        }
        if let Some(scratch) = &self.apc_scratch {
            // When: apc_scratch is active, the bytes belong to the open APC.
            if scratch.pending_esc || matches!(scratch.phase, ScratchPhase::Header) {
                // When: pending_esc or the Header phase decides what each byte means, none is payload yet.
                return 0;
            }
            return self.consume_apc_body(&bytes[..length_before(bytes, APC_STOPS)]);
        }
        if let Some(raw_osc) = &mut self.raw_osc {
            // When: raw_osc owns the string, its collector decides where a slice may go.
            return match raw_osc {
                RawOsc::Semantic { code, content, pending_esc: false } => {
                    let room = raw_osc_cap(*code).saturating_sub(content.len());
                    let taken = length_before(&bytes[..bytes.len().min(room)], OSC_STOPS);
                    content.extend_from_slice(&bytes[..taken]);
                    taken
                }
                RawOsc::Clipboard(collector) => {
                    collector.take_payload(bytes, |bytes| length_before(bytes, OSC_STOPS))
                }
                RawOsc::Iterm2 { capture, metadata_done: true, pending_esc: false } => {
                    capture.append_slice(&bytes[..length_before(bytes, IMAGE_STOPS)])
                }
                RawOsc::Refused { pending_esc: false } => length_before(bytes, OSC_STOPS),
                _ => 0,
            };
        }
        if self.pending_esc || self.discarding_oversized_escape {
            // When: pending_esc or a discard is active, the next byte decides what the string is.
            return 0;
        }
        match self.escape_family {
            EscapeFamily::Osc => {
                let room = MAX_ESCAPE_SEQUENCE_BYTES.saturating_sub(self.escape_bytes_in_flight);
                let taken = length_of_text(&bytes[..bytes.len().min(room)]);
                if taken > 0 {
                    self.escape_bytes_in_flight += taken;
                    self.inner.advance(&mut self.performer, &bytes[..taken]);
                }
                taken
            }
            EscapeFamily::DcsPassthrough => match &mut self.performer.dcs_capture {
                Some(capture) => {
                    let sixel = |byte: &u8| (0x20..=0x7e).contains(byte);
                    let taken = bytes.iter().position(|byte| !sixel(byte)).unwrap_or(bytes.len());
                    capture.append_slice(&bytes[..taken])
                }
                None => 0,
            },
            _ => 0,
        }
    }

    /// Give `payload` of the open APC to whatever its control section chose. Returns how much was
    /// taken: a refusal acts right after the byte that caused it.
    fn consume_apc_body(&mut self, payload: &[u8]) -> usize {
        let Some(scratch) = self.apc_scratch.as_mut() else {
            // When: apc_scratch vanished, there is no APC to feed.
            return 0;
        };
        let mut taken = payload.len();
        match scratch.phase {
            ScratchPhase::Header => {
                // When: phase is Header, no payload has begun.
                return 0;
            }
            ScratchPhase::Continue => {
                // When: phase is Continue, the slice belongs to the open transfer.
                if let Some(KittyTransfer::Loading { capture, .. }) =
                    self.performer.kitty_transfer.as_mut()
                {
                    taken = capture.append_slice(payload);
                    if capture.truncated {
                        self.refuse_open_transfer();
                    }
                }
            }
            ScratchPhase::New => {
                // When: phase is New, the slice is the new command's payload, kept only for an image.
                if let Some(capture) = scratch.payload.as_mut() {
                    taken = capture.append_slice(payload);
                    if taken > 0 && (capture.truncated || !capture.admitted()) {
                        self.refuse_new_payload();
                    }
                }
            }
            ScratchPhase::Swallow | ScratchPhase::Ignore => {
                // When: phase is Swallow or Ignore, the slice is discarded without staging.
            }
        }
        if let Some(scratch) = self.apc_scratch.as_mut() {
            scratch.seen = scratch.seen.saturating_add(taken);
        }
        taken
    }
}

#[cfg(test)]
#[path = "vt_body_tests.rs"]
mod vt_body_tests;
