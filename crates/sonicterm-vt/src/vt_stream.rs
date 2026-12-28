use super::vt_flood::TextAhead;
use super::*;
use sonicterm_grid::grid::printable_ascii_len;

impl EscapeFamily {
    fn from_ground(byte: u8) -> Self {
        // When: byte is ESC, begin parser-owned escape accounting; every other ground byte remains under vte's ground decoder.
        if byte == 0x1b {
            Self::Esc
        } else {
            Self::Ground
        }
    }

    fn after_byte(self, byte: u8) -> Self {
        match self {
            Self::Ground => Self::from_ground(byte),
            Self::Esc => match byte {
                b'[' => Self::Csi,
                b']' => Self::Osc,
                b'P' => Self::DcsEntry,
                b'X' | b'^' | b'_' => Self::String,
                0x1b => Self::Esc,
                0x18 | 0x1a | 0x30..=0x7e => Self::Ground,
                0x20..=0x2f => Self::EscIntermediate,
                _ => Self::Esc,
            },
            Self::EscIntermediate => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a | 0x30..=0x7e => Self::Ground,
                _ => Self::EscIntermediate,
            },
            Self::Csi => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a | 0x40..=0x7e => Self::Ground,
                _ => Self::Csi,
            },
            Self::Osc => match byte {
                0x1b => Self::Esc,
                0x07 | 0x18 | 0x1a => Self::Ground,
                _ => Self::Osc,
            },
            Self::DcsEntry => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a => Self::Ground,
                0x20..=0x2f => Self::DcsIntermediate,
                0x30..=0x3f => Self::DcsParam,
                0x40..=0x7e => Self::DcsPassthrough,
                _ => Self::DcsEntry,
            },
            Self::DcsParam => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a => Self::Ground,
                0x20..=0x2f => Self::DcsIntermediate,
                0x3c..=0x3f => Self::DcsIgnore,
                0x40..=0x7e => Self::DcsPassthrough,
                _ => Self::DcsParam,
            },
            Self::DcsIntermediate => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a => Self::Ground,
                0x30..=0x3f => Self::DcsIgnore,
                0x40..=0x7e => Self::DcsPassthrough,
                _ => Self::DcsIntermediate,
            },
            Self::DcsIgnore => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a => Self::Ground,
                _ => Self::DcsIgnore,
            },
            Self::DcsPassthrough => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a | 0x9c => Self::Ground,
                _ => Self::DcsPassthrough,
            },
            Self::String => match byte {
                0x1b => Self::Esc,
                0x18 | 0x1a => Self::Ground,
                _ => Self::String,
            },
        }
    }
}

/// The length of the CSI sequence at the start of `bytes`, when it is short, whole, and holds no
/// byte that would act inside it.
fn complete_csi_len(bytes: &[u8]) -> Option<usize> {
    const MAX_WHOLE_CSI_BYTES: usize = 64;
    if bytes.get(1) != Some(&b'[') {
        // When: the second of bytes is not `[`, another kind of sequence starts, or the chunk ends.
        return None;
    }
    let body = &bytes[2..bytes.len().min(MAX_WHOLE_CSI_BYTES)];
    let end = body.iter().position(|byte| !(0x20..=0x3f).contains(byte));
    #[cfg(test)]
    vt_stream_tests::note_examined(2 + end.unwrap_or(body.len()));
    let end = end?;
    (0x40..=0x7e).contains(&body[end]).then_some(end + 3)
}

/// The valid text at the start of `bytes`, up to the first C0 control. The look-ahead is bounded,
/// so input that stops the writer at every character is still read in linear time.
pub(super) fn valid_text(bytes: &[u8]) -> &str {
    const MAX_TEXT_BYTES: usize = 256;
    let window = &bytes[..bytes.len().min(MAX_TEXT_BYTES)];
    let span = &window[..valid_text_len(window)];
    #[cfg(test)]
    vt_stream_tests::note_examined((span.len() + 4).min(window.len()));
    debug_assert!(std::str::from_utf8(span).is_ok());
    // SAFETY: valid_text_len counts only whole characters in the encodings UTF-8 allows.
    unsafe { std::str::from_utf8_unchecked(span) }
}

/// The length of the characters at the start of `bytes` that are whole, valid and no C0 control.
/// Checking and looking for the end in one pass reads most text four bytes at a time.
fn valid_text_len(bytes: &[u8]) -> usize {
    let mut offset = 0;
    while let Some(next) = bytes.get(offset..offset + 4) {
        if (0x20..=0x7e).contains(&next[0]) {
            // When: contains holds for ASCII, the whole run of it is checked in blocks.
            offset += printable_ascii_len(&bytes[offset..]);
            continue;
        }
        let word = u32::from_le_bytes([next[0], next[1], next[2], next[3]]);
        let (lead, second) = (next[0], next[1]);
        // A lead byte's own length, once every byte that must follow it has the `10` prefix. Where the
        // first byte allows shorter or too large values, or a surrogate, the second byte rules them out.
        let length = if word & 0x00c0_c0f0 == 0x0080_80e0 {
            // `word` starts a three-byte character, two bytes go on.
            let allowed = match lead {
                0xe0 => second >= 0xa0,
                0xed => second < 0xa0,
                _ => true,
            };
            3 * usize::from(allowed)
        } else if word & 0xc0e0 == 0x80c0 {
            // When: `word` starts with a two-byte lead and one byte that goes on.
            2 * usize::from(lead >= 0xc2)
        } else if word & 0xc0c0_c0f8 == 0x8080_80f0 {
            // When: `word` is a four-byte lead and three bytes that go on.
            let allowed = match lead {
                0xf0 => second >= 0x90,
                0xf4 => second < 0x90,
                _ => lead < 0xf4,
            };
            4 * usize::from(allowed)
        } else {
            // When: `word` starts no valid character and no text byte.
            0
        };
        if length == 0 {
            // When: length is zero, a control or malformed bytes end the text; vte owns them.
            return offset;
        }
        offset += length;
    }
    // Fewer than four bytes are left, so they are read as a character that could be cut.
    let rest = &bytes[offset..];
    let end = rest.iter().position(|byte| *byte < 0x20 || *byte == 0x7f).unwrap_or(rest.len());
    let valid =
        std::str::from_utf8(&rest[..end]).map_or_else(|error| error.valid_up_to(), str::len);
    offset + valid
}

impl Parser {
    /// Feed raw PTY bytes and drain queued events.
    ///
    /// In ground state, printable runs, valid UTF-8 text, line controls and whole CSI sequences
    /// are taken as units. Every other byte, and a unit the end of `bytes` cuts, goes through the
    /// per-byte parser, so where a stream is cut never changes what it does.
    pub fn advance(&mut self, bytes: &[u8]) -> Vec<VtEvent> {
        self.advance_prefix(bytes).1
    }

    /// Consume through the next reply-producing byte; deliver returned replies outside parser locks before resuming the suffix.
    pub fn advance_with_replies(&mut self, bytes: &[u8]) -> (usize, Vec<VtEvent>, Vec<u8>) {
        *self.performer.captured_replies.get_mut() = Some(Vec::new());
        let (consumed, events) = self.advance_prefix(bytes);
        let replies = self.performer.captured_replies.get_mut().take().unwrap();
        (consumed, events, replies)
    }

    fn advance_prefix(&mut self, bytes: &[u8]) -> (usize, Vec<VtEvent>) {
        // A tap whose readers all left is freed here, under the parser's own lock.
        self.release_idle_tap();
        let mut offset = 0;
        let len = bytes.len();
        while offset < len {
            if self
                .performer
                .captured_replies
                .borrow()
                .as_ref()
                .is_some_and(|bytes| !bytes.is_empty())
            {
                // When: captured_replies is nonempty, yield before another byte can grow staging or overtake delivery.
                break;
            }
            if std::mem::take(&mut self.kitty_yield)
                && self.performer.captured_replies.borrow().is_some()
            {
                // When: kitty_yield is set and captured_replies collects per prefix, yield so the host's reply comes first.
                break;
            }
            if std::mem::take(&mut self.performer.image_yield)
                && self.performer.captured_replies.borrow().is_some()
            {
                // When: image_yield is set and captured_replies collects per prefix, yield so the
                // host moves the cursor past the image before the text after it is parsed.
                break;
            }
            if self.escape_family != EscapeFamily::Ground
                || self.apc_scratch.is_some()
                || self.raw_osc.is_some()
            {
                // When: escape_family, apc_scratch or raw_osc shows an open string, its payload is taken in slices.
                let taken = self.consume_body(&bytes[offset..]);
                if taken > 0 {
                    // When: taken is positive, a refusal may owe a reply before the next byte.
                    offset += taken;
                    continue;
                }
            }
            if self.discarding_oversized_escape {
                // When: discarding_oversized_escape owns this byte, so feeding vte could print a cancelled payload into the grid.
                self.consume_discarded_escape_byte(bytes[offset]);
                offset += 1;
                continue;
            }
            if self.apc_scratch.is_some() {
                // When: apc_scratch is active, the byte belongs to a chunk of the open kitty transfer.
                // CAN or SUB aborts the whole transfer, not just this APC.
                if matches!(bytes[offset], 0x18 | 0x1a) {
                    self.abort_in_flight_apc();
                    self.reset_cancelled_escape();
                } else {
                    // When: matches finds neither CAN nor SUB in bytes, offset's byte feeds the scratch state machine.
                    self.consume_apc_scratch_byte(bytes[offset]);
                }
                offset += 1;
                continue;
            }
            if self.performer.dcs_capture.is_some() && matches!(bytes[offset], 0x18 | 0x1a) {
                // When: dcs_capture receives CAN or SUB, abort the sequence before its remaining bytes can become image data.
                self.inner = vte::Parser::new();
                self.reset_cancelled_escape();
                offset += 1;
                continue;
            }
            if self.performer.decrqss_awaiting_backslash && bytes[offset] != b'\\' {
                // Abandon the pending query before an unrelated OSC/APC can bypass vte.
                self.performer.clear_decrqss();
            }
            if self.raw_osc.is_some() && self.consume_raw_osc_byte(bytes[offset]) {
                // When: consume_raw_osc_byte owns bytes[offset], bypass vte so its private OSC Vec cannot retain a second copy.
                offset += 1;
                continue;
            }
            if self.escape_family == EscapeFamily::Esc && self.pending_esc && bytes[offset] == b'_'
            {
                // When: escape_family is Esc, pending_esc is set, and bytes[offset] is underscore, reset vte before Kitty takes ownership.
                self.inner = vte::Parser::new();
                self.pending_esc = false;
                self.begin_apc();
                offset += 1;
                continue;
            }
            if self.escape_family == EscapeFamily::Ground
                && self.performer.fast_path_ready
                && bytes[offset..].starts_with(b"\x1b_")
            {
                // When: escape_family is Ground and ESC underscore is contiguous, Kitty capture owns the sequence before vte can swallow it.
                self.begin_apc();
                offset += 2;
                continue;
            }
            if self.escape_family == EscapeFamily::Ground
                && self.performer.fast_path_ready
                && bytes[offset] == 0x9f
            {
                // When: escape_family is Ground and byte is C1 APC, Kitty capture owns the sequence exactly like ESC underscore.
                self.begin_apc();
                offset += 1;
                continue;
            }
            if self.escape_family == EscapeFamily::Ground && self.performer.fast_path_ready {
                // When: escape_family is Ground, whole runs and sequences need no per-byte state.
                let taken = self.consume_ground(&bytes[offset..]);
                if taken > 0 {
                    // When: taken is positive, a reply may now be owed before the next byte.
                    offset += taken;
                    continue;
                }
            }
            self.feed_vte_byte(bytes[offset]);
            offset += 1;
        }
        // Keep cold allocation out of the scroll loop. Every consumer can borrow the packed rows.
        self.performer.grid.compact_cold_history_after_output();
        self.log_history_cut();
        // One summary per advance, after every change in it.
        self.performer.publish_program_status();
        (offset, std::mem::take(&mut self.performer.events))
    }

    /// Consume whole units from ground state: printable runs, line controls, valid UTF-8 and SGR
    /// sequences, none of which can owe a reply or open a capture. Any other complete CSI ends the
    /// span, so the caller can deliver what it asks for. Zero leaves the first byte to the per-byte
    /// path, which also owns a sequence cut by the end of `bytes`.
    fn consume_ground(&mut self, bytes: &[u8]) -> usize {
        let mut offset = 0;
        let mut ahead = TextAhead::default();
        while let Some(&byte) = bytes.get(offset) {
            let rest = &bytes[offset..];
            match byte {
                0x20..=0x7e => {
                    let length = printable_ascii_len(rest);
                    #[cfg(test)]
                    vt_stream_tests::note_examined(length);
                    self.performer.print_ascii_run(&rest[..length]);
                    offset += length;
                }
                0x08..=0x0d => {
                    self.performer.execute(byte);
                    offset += 1;
                    if byte == b'\n' {
                        let taken = self.performer.take_unseen_lines(bytes, offset, &mut ahead);
                        #[cfg(test)]
                        {
                            self.performer.unseen_bytes += taken;
                        }
                        offset += taken;
                    }
                }
                0x1b => {
                    // When: byte is ESC, only a whole CSI is taken here.
                    let Some(length) = complete_csi_len(rest) else {
                        // When: complete_csi_len finds no whole CSI, vte and the captures own the bytes.
                        break;
                    };
                    self.performer.clear_decrqss();
                    offset += length;
                    if self.performer.run_plain_csi(&rest[2..length - 1], rest[length - 1]) {
                        // When: run_plain_csi took the sequence, nothing else needs to see it.
                        continue;
                    }
                    self.inner.advance(&mut self.performer, &rest[..length]);
                    break;
                }
                0xc2..=0xf4 => {
                    // When: byte leads a character, valid text is written without vte.
                    let length = self.performer.print_text_run(valid_text(rest));
                    if length == 0 {
                        // When: length is zero, the character is a C1 control, malformed or cut short.
                        break;
                    }
                    offset += length;
                }
                _ => {
                    // When: byte is another control or malformed, the per-byte path owns it.
                    break;
                }
            }
        }
        if offset > 0 {
            // Every unit ends in ground, where execute and csi_dispatch leave the flag clear.
            self.performer.fast_path_ready = true;
        }
        offset
    }

    pub(super) fn feed_vte_byte(&mut self, byte: u8) {
        if self.performer.dcs_capture.is_some() && matches!(byte, 0x18 | 0x1a) {
            // When: dcs_capture receives CAN or SUB, reset vte before cancelled image bytes can survive to unhook.
            self.inner = vte::Parser::new();
            self.reset_cancelled_escape();
            return;
        }
        let started_escape = self.escape_family == EscapeFamily::Ground
            && EscapeFamily::from_ground(byte) != EscapeFamily::Ground;
        if started_escape {
            self.escape_bytes_in_flight = 1;
        } else if self.escape_family != EscapeFamily::Ground && self.performer.dcs_capture.is_none()
        {
            // When: escape_family is non-Ground and dcs_capture is absent, enforce the generic retention cap.
            self.escape_bytes_in_flight = self.escape_bytes_in_flight.saturating_add(1);
            if self.escape_bytes_in_flight > MAX_ESCAPE_SEQUENCE_BYTES {
                // When: escape_bytes_in_flight exceeds MAX_ESCAPE_SEQUENCE_BYTES, discard through the sequence terminator.
                let pending_esc = self.pending_esc;
                self.begin_discarding_oversized_escape(pending_esc);
                self.consume_discarded_escape_byte(byte);
                return;
            }
        }
        self.performer.observe_decrqss_terminator(byte);
        self.observe_osc_byte(byte);
        let was_fast_path_ready = self.performer.fast_path_ready;
        self.performer.fast_path_ready = false;
        let previous_family = self.escape_family;
        self.inner.advance(&mut self.performer, &[byte]);
        self.escape_family = previous_family.after_byte(byte);
        if self.escape_family == EscapeFamily::Ground {
            self.escape_bytes_in_flight = 0;
            if previous_family != EscapeFamily::Ground || (was_fast_path_ready && byte < 0xc0) {
                self.performer.fast_path_ready = true;
            }
            if matches!(byte, 0xc2..=0xf4) {
                // vte holds a lead byte even if printing the malformed character before it set
                // fast_path_ready, and nothing may be written ahead of it.
                self.performer.fast_path_ready = false;
            }
        }
        if matches!(byte, 0x18 | 0x1a) {
            self.reset_cancelled_escape();
        }
    }

    pub(super) fn reset_cancelled_escape(&mut self) {
        self.raw_osc = None;
        self.iterm2_metadata_len = 0;
        self.pending_esc = false;
        self.apc_scratch = None;
        self.performer.dcs_capture = None;
        self.performer.clear_decrqss();
        self.escape_bytes_in_flight = 0;
        self.discarding_oversized_escape = false;
        self.discard_escape_pending_esc = false;
        self.discard_exits_on_newline = false;
        self.escape_family = EscapeFamily::Ground;
        self.performer.fast_path_ready = true;
    }

    /// Say once that history is cut to its memory budget, since a higher row setting then does nothing.
    fn log_history_cut(&mut self) {
        let dropped_rows = self.performer.grid.budget_trimmed_rows();
        if dropped_rows > 0 && !self.history_cut_logged {
            self.history_cut_logged = true;
            tracing::warn!(
                kept_rows = self.performer.grid.primary_screen().scrollback_len(),
                dropped_rows,
                "scrollback is cut to fit its memory budget; a higher [terminal] scrollback keeps no more rows"
            );
        }
    }

    fn begin_discarding_oversized_escape(&mut self, pending_esc: bool) {
        tracing::warn!(
            limit = MAX_ESCAPE_SEQUENCE_BYTES,
            "escape sequence exceeded memory limit; discarding through terminator"
        );
        self.inner = vte::Parser::new();
        self.raw_osc = None;
        self.performer.dcs_capture = None;
        self.performer.clear_decrqss();
        self.pending_esc = false;
        self.discarding_oversized_escape = true;
        self.discard_escape_pending_esc = pending_esc;
        self.performer.fast_path_ready = false;
    }

    fn consume_discarded_escape_byte(&mut self, byte: u8) {
        let string_terminated = match self.escape_family {
            EscapeFamily::Osc => {
                byte == 0x07 || byte == 0x9c || (self.discard_escape_pending_esc && byte == b'\\')
            }
            EscapeFamily::DcsEntry
            | EscapeFamily::DcsParam
            | EscapeFamily::DcsIntermediate
            | EscapeFamily::DcsIgnore
            | EscapeFamily::DcsPassthrough
            | EscapeFamily::String => {
                byte == 0x9c || (self.discard_escape_pending_esc && byte == b'\\')
            }
            EscapeFamily::Ground
            | EscapeFamily::Esc
            | EscapeFamily::EscIntermediate
            | EscapeFamily::Csi => false,
        };
        let final_byte = match self.escape_family {
            EscapeFamily::Csi => (0x40..=0x7e).contains(&byte),
            EscapeFamily::Esc | EscapeFamily::EscIntermediate => (0x30..=0x7e).contains(&byte),
            EscapeFamily::Ground
            | EscapeFamily::Osc
            | EscapeFamily::DcsEntry
            | EscapeFamily::DcsParam
            | EscapeFamily::DcsIntermediate
            | EscapeFamily::DcsIgnore
            | EscapeFamily::DcsPassthrough
            | EscapeFamily::String => false,
        };
        let abandoned_by_newline = self.discard_exits_on_newline && byte == b'\n';
        let terminated =
            string_terminated || final_byte || abandoned_by_newline || matches!(byte, 0x18 | 0x1a);
        if terminated {
            // When: terminated marks the escape boundary, so parser ground may resume without exposing discarded payload bytes.
            self.discarding_oversized_escape = false;
            self.discard_escape_pending_esc = false;
            self.discard_exits_on_newline = false;
            self.escape_bytes_in_flight = 0;
            self.performer.fast_path_ready = true;
            self.escape_family = EscapeFamily::Ground;
            // A newline is the user's output, not the transfer's terminator,
            // so it has to reach the grid rather than be eaten as one.
            if abandoned_by_newline {
                self.performer.execute(b'\n');
            }
            return;
        }
        self.discard_escape_pending_esc = byte == 0x1b;
    }

    pub(super) fn finish_escape(&mut self) {
        self.escape_bytes_in_flight = 0;
        self.iterm2_metadata_len = 0;
        self.escape_family = EscapeFamily::Ground;
        self.performer.fast_path_ready = true;
    }
}

#[cfg(test)]
#[path = "vt_stream_tests.rs"]
mod vt_stream_tests;

#[cfg(test)]
#[path = "vt_stream_chunks_tests.rs"]
mod vt_stream_chunks_tests;
