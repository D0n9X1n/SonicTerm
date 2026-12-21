//! Redact the pane's token before any byte enters a diagnostic ring. Each direction owns
//! its own partial match; a read, discontinuity or stop never flushes an ambiguous suffix.

const LABEL: &[u8] = b"sonicterm_token=";
const MASK: &[u8] = b"<redacted>";

/// Streaming filter for raw terminal diagnostics. Its private state is never printable.
pub struct ByteRedactor {
    token: Box<[u8]>,
    pending: Vec<u8>,
    hex_left: usize,
}

impl ByteRedactor {
    pub(super) fn new(token: Option<&str>) -> Self {
        let token = token.unwrap_or_default().as_bytes();
        Self {
            token: token.into(),
            pending: Vec::with_capacity(LABEL.len().max(token.len())),
            hex_left: 0,
        }
    }

    /// Emit unambiguous bytes, retaining a possible token or label prefix for the next call.
    pub fn filter(&mut self, bytes: &[u8], mut emit: impl FnMut(u8)) {
        for &byte in bytes {
            if self.hex_left != 0 {
                // When: hex_left is nonzero, a labelled value may continue across calls.
                if byte.is_ascii_hexdigit() {
                    // When: byte is hexadecimal, suppress it until the labelled span ends.
                    self.hex_left -= 1;
                    continue;
                }
                self.hex_left = 0;
            }
            self.pending.push(byte);
            while !self.pending.is_empty() {
                if self.pending == LABEL {
                    for &part in LABEL.iter().chain(MASK) {
                        emit(part);
                    }
                    self.hex_left = 64;
                    self.pending.clear();
                } else if self.pending == self.token.as_ref() {
                    // When: pending matches the token itself, even unlabelled bytes are private.
                    for &part in MASK {
                        emit(part);
                    }
                    self.pending.clear();
                } else if LABEL.starts_with(&self.pending) || self.token.starts_with(&self.pending)
                {
                    // When: pending is a partial match, even an intervening read must not release it.
                    break;
                } else {
                    // When: pending cannot start a match, only its first byte is known to be safe.
                    emit(self.pending.remove(0));
                }
            }
        }
    }
}
