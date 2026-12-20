use super::*;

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

impl Parser {
    /// Feed raw PTY bytes and drain queued events.
    ///
    /// In ground state, the ASCII fast path searches for ESC, BEL or LF and reuses
    /// that bound within this call. It writes only verified printable runs (`0x20` to
    /// `0x7e`) directly to the grid. Other bytes still go through the parser.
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
        // Absolute within this slice only: a yield can resume with a different buffer.
        let mut next_delimiter = None;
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
            if self.consume_raw_osc_byte(bytes[offset]) {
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
            // When: escape_family is Ground and performer permits it, choose the printable ASCII bypass rather than vte.
            if self.escape_family == EscapeFamily::Ground && self.performer.fast_path_ready {
                // At equality the delimiter still needs scalar dispatch. A control or UTF-8
                // character before it ends a printable run without invalidating the search.
                let bound = match next_delimiter {
                    Some(bound) if offset <= bound => bound,
                    _ => {
                        let relative = memchr::memchr3(0x1B, 0x07, 0x0A, &bytes[offset..])
                            .unwrap_or(len - offset);
                        #[cfg(test)]
                        vt_stream_tests::note_search(relative, len - offset);
                        let bound = offset + relative;
                        next_delimiter = Some(bound);
                        bound
                    }
                };
                let upper = bound - offset;
                let mut run_end = 0;
                while run_end < upper {
                    let byte = bytes[offset + run_end];
                    if !(0x20..=0x7E).contains(&byte) {
                        // When: byte is not printable ASCII, stop before the fast path bypasses vte control or UTF-8 decoding.
                        break;
                    }
                    run_end += 1;
                }
                // When: run_end covers printable ASCII, so direct graphic dispatch preserves the same cells while skipping vte.
                if run_end > 0 {
                    self.performer.print_ascii_run(&bytes[offset..offset + run_end]);
                    offset += run_end;
                    continue;
                }
            }
            self.feed_vte_byte(bytes[offset]);
            offset += 1;
        }
        // Keep cold allocation out of the scroll loop. Every consumer can borrow the packed rows.
        self.performer.grid.compact_cold_history();
        // One summary per advance, after every change in it.
        self.performer.publish_program_status();
        (offset, std::mem::take(&mut self.performer.events))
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
