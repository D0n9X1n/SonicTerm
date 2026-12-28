use super::*;

impl MediaCapture {
    pub(super) fn new(
        pool: &Arc<CaptureStagingPool>,
        protocol: MediaProtocol,
        metadata: String,
    ) -> Self {
        Self {
            protocol,
            metadata,
            data: Vec::new(),
            truncated: false,
            seen: 0,
            growth_exhausted: false,
            reservation: StagingReservation::admit(pool),
        }
    }

    /// Bytes this capture is holding, counting reserved capacity.
    ///
    /// Capacity rather than length because that is what the allocator is
    /// actually holding: a capture that grew and was truncated still owns the
    /// larger buffer.
    pub(super) fn retained_bytes(&self) -> usize {
        self.data.capacity().saturating_add(self.metadata.capacity())
    }

    pub(super) fn append_byte(&mut self, byte: u8) {
        self.seen = self.seen.saturating_add(1);

        if self.data.len() < self.reservation.budget() {
            // When: data still fits its reservation budget, so keeping byte preserves a complete payload without exceeding the pool.
            self.data.push(byte);
            return;
        }

        // Full. Ask the growth pool for a larger budget, once: a capture that
        // has been refused keeps receiving bytes, and retrying per byte would
        // put a contended atomic on the hot path of a transfer that is already
        // known to be capped.
        if !self.growth_exhausted && self.reservation.try_double() {
            // When: growth_exhausted is clear and reservation doubles, so byte can be kept without staging beyond the granted capacity.
            self.data.push(byte);
            return;
        }

        if !self.truncated {
            tracing::warn!(
                protocol = ?self.protocol,
                payload_bytes = self.seen,
                budget = self.reservation.budget(),
                cap = MAX_MEDIA_PAYLOAD_BYTES,
                "media payload exceeded staging limit; refusing whole image"
            );
        }
        self.growth_exhausted = true;
        self.truncated = true;
    }

    /// Append `bytes` as [`Self::append_byte`] would one by one, and return how many were taken. That
    /// is all of them, or those up to and including the byte that first finds no room, so its owner
    /// can react. A capture already refused takes the rest at once, so its input is scanned once.
    pub(super) fn append_slice(&mut self, bytes: &[u8]) -> usize {
        let mut taken = 0;
        while taken < bytes.len() {
            let room = self.reservation.budget().saturating_sub(self.data.len());
            let count = room.min(bytes.len() - taken);
            if count == 0 && self.truncated && self.growth_exhausted {
                // When: truncated and growth_exhausted hold, no later byte can be kept either.
                self.seen = self.seen.saturating_add(bytes.len() - taken);
                return bytes.len();
            }
            if count == 0 {
                // When: count is zero, one byte asks for more staging or learns that there is none.
                self.append_byte(bytes[taken]);
                taken += 1;
                if self.truncated {
                    // When: the capture is truncated, its owner has to react before the next byte.
                    break;
                }
                continue;
            }
            self.data.extend_from_slice(&bytes[taken..taken + count]);
            self.seen = self.seen.saturating_add(count);
            taken += count;
        }
        taken
    }

    /// Whether this capture was admitted to the staging pools.
    ///
    /// A refused capture holds no staging and has kept no bytes, so it has
    /// nothing to dispatch.
    pub(super) fn admitted(&self) -> bool {
        self.reservation.admitted()
    }

    /// Whether this capture holds the whole payload it was offered.
    pub(super) fn whole(&self) -> bool {
        self.admitted() && !self.truncated
    }

    /// Dispatch the payload, unless it is not the whole picture.
    ///
    /// A capture that was refused, or admitted and then cut, is dropped rather
    /// than surfaced, for the reason [`Parser::cancel_capture`] gives for
    /// discarding a partial one: a fragment of an image decodes to nothing
    /// useful, so surfacing it would trade memory for a broken picture instead
    /// of no picture.
    ///
    /// For Sixel the distinction is load-bearing rather than theoretical. Its
    /// decoder paints whatever bytes it is given and reports the bounding box
    /// of what it painted, so a cut payload decodes to a real image containing
    /// the top fraction of the picture — byte-identical to the whole one for
    /// as far as it goes, with nothing in it marking it incomplete. A user
    /// cannot tell that image from a complete one that happens to be shorter.
    pub(super) fn into_event(self, row: u16, col: u16) -> Option<MediaEvent> {
        if !self.whole() {
            // When: whole is false, dispatch would expose a refused capture or a silently truncated Sixel image.
            return None;
        }
        Some(MediaEvent {
            protocol: self.protocol,
            row,
            col,
            metadata: self.metadata,
            data: self.data,
            scroll_mark: 0,
        })
    }

    pub(super) fn into_iterm2_event(
        self,
        row: u16,
        col: u16,
        metadata: &[u8],
    ) -> Option<MediaEvent> {
        if !self.whole() {
            // When: whole is false, never allocate event metadata for a refused or truncated iTerm2 payload.
            return None;
        }
        let MediaCapture { protocol, data, reservation, .. } = self;
        drop(reservation);
        Some(MediaEvent {
            protocol,
            row,
            col,
            metadata: String::from_utf8_lossy(metadata).into_owned(),
            data,
            scroll_mark: 0,
        })
    }

    /// Dispatch a kitty payload, which holds no control section.
    ///
    /// `None` when any chunk could not be staged whole, for the same reason a single capture is
    /// never dispatched in part.
    pub(super) fn into_kitty_payload_event(
        self,
        metadata: String,
        row: u16,
        col: u16,
    ) -> Option<MediaEvent> {
        if !self.whole() {
            // When: whole is false, some chunk was refused or cut, so the image would be a fragment.
            return None;
        }
        Some(MediaEvent {
            protocol: MediaProtocol::Kitty,
            row,
            col,
            metadata,
            data: self.data,
            scroll_mark: 0,
        })
    }
}

/// Parse an iTerm2 `File=...` inline media payload.
///
/// Returns `None` for a payload larger than a capture may hold, rather than a
/// capped one: the bytes past the cap are the rest of the image, and an image
/// missing its tail decodes to nothing for a base64 protocol. Dispatching the
/// prefix would cost a decode that is guaranteed to fail.
pub(super) fn parse_iterm2_file_event(payload: &[u8], row: u16, col: u16) -> Option<MediaEvent> {
    if !payload.starts_with(b"File=") {
        // When: payload lacks the iTerm2 File prefix, do not reinterpret an unrelated OSC 1337 command as media.
        return None;
    }
    let (metadata, data) = split_once_byte(payload, b':')?;
    if data.len() > MAX_MEDIA_PAYLOAD_BYTES {
        // When: data exceeds MAX_MEDIA_PAYLOAD_BYTES, refuse the whole image rather than dispatching a partial base64 payload.
        tracing::warn!(
            payload_bytes = data.len(),
            cap = MAX_MEDIA_PAYLOAD_BYTES,
            "inline media payload refused: larger than a capture may hold"
        );
        return None;
    }
    Some(MediaEvent {
        protocol: MediaProtocol::Iterm2File,
        row,
        col,
        metadata: String::from_utf8_lossy(metadata).into_owned(),
        data: data.to_vec(),
        scroll_mark: 0,
    })
}

impl Parser {
    /// The payload capture of the kitty APC in flight, if it reserved one.
    fn apc_payload(&self) -> Option<&MediaCapture> {
        self.apc_scratch.as_ref().and_then(|scratch| scratch.payload.as_ref())
    }

    /// The capture an open kitty transfer holds between chunks, if any.
    fn kitty_transfer_capture(&self) -> Option<&MediaCapture> {
        match &self.performer.kitty_transfer {
            Some(vt_kitty_stream::KittyTransfer::Loading { capture, .. }) => Some(capture),
            Some(vt_kitty_stream::KittyTransfer::Aborted { .. }) | None => None,
        }
    }

    /// Bytes and buffers this parser is holding mid-sequence.
    ///
    /// Covers the in-flight media capture, the raw OSC palette accumulator, and
    /// reserved capacity in both. Excludes the grid, the hyperlink registry and
    /// the persistent program metadata ([`Self::program_metadata_amount`]),
    /// which report their own retention: a pane composes these figures rather
    /// than any one of them restating another.
    ///
    /// Items count live APC, DCS, or iTerm2 OSC capture buffers, which is at most
    /// one per parser — see [`Self::live_capture_count`].
    #[must_use]
    pub fn retained_amount(&self) -> ResourceAmount {
        let capture_bytes = self
            .apc_payload()
            .into_iter()
            .chain(self.performer.dcs_capture.iter())
            .chain(self.kitty_transfer_capture())
            .map(MediaCapture::retained_bytes)
            .sum::<usize>();
        let osc_bytes = match &self.raw_osc {
            Some(RawOsc::Semantic { content, .. }) => content.capacity(),
            Some(RawOsc::Iterm2 { capture, .. }) => capture.retained_bytes(),
            Some(RawOsc::Clipboard(_)) => self.clipboard_retained_bytes(),
            Some(RawOsc::KittyClipboard(_)) => self.kitty_clipboard_retained_bytes(),
            Some(RawOsc::Probe { .. } | RawOsc::Refused { .. }) | None => 0,
        };
        // OSC 99 chunks wait here until their notification completes, at most MAX_NOTIFY_BYTES.
        let notify_bytes = self.performer.kitty_notifications.retained_bytes();
        ResourceAmount {
            bytes: capture_bytes.saturating_add(osc_bytes).saturating_add(notify_bytes),
            items: self.live_capture_count(),
        }
    }

    /// Bytes received by the media capture currently in flight.
    ///
    /// Advances only while that capture is receiving, then returns to zero when
    /// it completes or is cancelled. A host samples this only while
    /// [`Self::live_capture_count`] is non-zero; equal consecutive values then
    /// distinguish a stalled capture from one that is still receiving.
    ///
    /// Paired with [`Parser::cancel_capture`], this is what lets a stalled
    /// transfer's staging be reclaimed. Neither half is useful alone: the
    /// parser cannot decide *when*, and the host cannot reach *what*.
    #[must_use]
    pub fn capture_progress(&self) -> usize {
        let direct = self
            .performer
            .dcs_capture
            .iter()
            .chain(self.kitty_transfer_capture())
            .map(|capture| capture.seen)
            .sum::<usize>()
            .saturating_add(self.apc_scratch.as_ref().map_or(0, |scratch| scratch.seen))
            .saturating_add(match &self.performer.kitty_transfer {
                Some(vt_kitty_stream::KittyTransfer::Loading { chunk_seen, .. }) => *chunk_seen,
                Some(vt_kitty_stream::KittyTransfer::Aborted { .. }) | None => 0,
            });
        let osc = match &self.raw_osc {
            Some(RawOsc::Iterm2 { capture, .. }) => capture.seen,
            Some(
                RawOsc::Probe { .. }
                | RawOsc::Semantic { .. }
                | RawOsc::Refused { .. }
                | RawOsc::Clipboard(_)
                | RawOsc::KittyClipboard(_),
            )
            | None => 0,
        };
        direct.saturating_add(osc)
    }

    /// Abandon any capture or raw OSC accumulation in flight, releasing
    /// its retained allocation.
    ///
    /// Returns the bytes released; pending OSC 99 chunks count only when an OSC 99 in flight is
    /// cancelled, which drops them. The partially-received payload is
    /// discarded rather than dispatched: a fragment of an image decodes to
    /// nothing useful, so surfacing it would trade memory for a broken
    /// picture instead of no picture.
    ///
    /// The sender is not told, so the rest of the transfer keeps arriving.
    /// Those bytes are swallowed rather than returned to ground: a payload is
    /// printable ASCII end to end, so a parser back in ground would print
    /// megabytes of base64 into the grid — the user would lose the image
    /// *and* the screen. The discard ends at the transfer's terminator, or at
    /// the first newline if the sender died and no terminator is ever coming.
    /// A title, CWD, link, program, color or user-variable OSC in flight is discarded through
    /// its own collector's terminators instead, as an over-cap one is, and an
    /// open kitty upload reclaimed beside it leaves that discard in place.
    ///
    /// Intended for a capture the host has determined is stalled — see
    /// [`Parser::capture_progress`]. Cancelling one that is merely slow costs
    /// the user their transfer, so the staleness threshold belongs to the host
    /// where the clock and the user's configuration both are.
    ///
    /// Returns 0 and does nothing only when neither a media capture nor a raw
    /// OSC palette accumulation is retaining bytes.
    pub fn cancel_capture(&mut self) -> usize {
        // Pending OSC 99 chunks are freed only when the cancelled OSC is itself an OSC 99 chunk;
        // otherwise they stay, so they are not counted as released.
        let notify_freed = matches!(self.raw_osc, Some(RawOsc::Semantic { code: 99, .. }));
        let kept_bytes = if notify_freed {
            0
        } else {
            // When: no OSC 99 is in flight (`notify_freed` false), its pending chunks are kept.
            self.performer.kitty_notifications.retained_bytes()
        };
        let released = self.retained_amount().bytes.saturating_sub(kept_bytes);
        // Whether a title, CWD, link, program or color OSC is in flight, accepted or already
        // refused, and whether its last byte was an ESC that may start ST.
        let semantic = match self.raw_osc.as_ref() {
            Some(RawOsc::Semantic { pending_esc, .. } | RawOsc::Refused { pending_esc }) => {
                Some(*pending_esc)
            }
            Some(RawOsc::KittyClipboard(collector)) => {
                // An open OSC 5522 packet is dropped whole and swallowed as a refused semantic
                // OSC is, so no part of it is raised or printed.
                Some(collector.pending_esc)
            }
            Some(RawOsc::Clipboard(_)) => {
                // When: RawOsc::Clipboard is open, it aborts like the host's expiry and the rest
                // of the OSC is swallowed through its terminator.
                self.abort_clipboard_stream();
                return 0;
            }
            _ => None,
        };
        if released == 0 && self.live_capture_count() == 0 && semantic.is_none() {
            // When: released and live_capture_count show no capture, keep ground unchanged rather than swallowing ordinary output.
            return 0;
        }
        self.abort_in_flight_apc();
        let in_sequence = self.apc_scratch.is_some()
            || self.performer.dcs_capture.is_some()
            || self.raw_osc.is_some();
        self.abort_kitty_transfer();
        if let Some(pending_esc) = semantic {
            // When: semantic holds an OSC in flight, it becomes a refusal in the collector's own
            // framing: only its BEL, ST, CAN or SUB ends it, never 0x9c or a newline.
            if let Some(RawOsc::Semantic { code, content, .. }) = self.raw_osc.as_ref() {
                self.performer.invalidate_semantic_osc(*code, content);
            }
            self.raw_osc = Some(RawOsc::Refused { pending_esc });
            return released;
        }
        if !in_sequence {
            // When: in_sequence is false, only a kitty transfer was open between chunks; ground stays, later chunks are swallowed.
            return released;
        }
        let escape_family = if matches!(self.raw_osc, Some(RawOsc::Iterm2 { .. })) {
            EscapeFamily::Osc
        } else {
            // With no iTerm2 capture, the cancelled sequence is an APC or DCS string.
            EscapeFamily::String
        };
        self.inner = vte::Parser::new();
        self.reset_cancelled_escape();
        // OSC payloads also accept BEL, unlike APC/DCS strings.
        self.escape_family = escape_family;
        self.discarding_oversized_escape = true;
        self.discard_escape_pending_esc = false;
        self.discard_exits_on_newline = true;
        self.performer.fast_path_ready = false;
        released
    }

    /// Number of media captures currently accumulating.
    ///
    /// Beginning another escape family ends or cancels a capture already in
    /// flight, so APC, DCS, and iTerm2 OSC slots are alternatives rather than
    /// addends. That exclusivity is what needs holding, so it is exposed for
    /// assertion rather than left as an emergent property.
    ///
    /// An open kitty transfer counts as the parser's capture between its chunks: its later chunks
    /// read their headers into scratch and stream into the transfer's reservation, so the transfer
    /// and a staged APC are never both live.
    #[must_use]
    pub fn live_capture_count(&self) -> usize {
        // A kitty APC in flight is the open transfer's chunk or its own capture, never both.
        usize::from(self.apc_scratch.is_some() || self.kitty_transfer_capture().is_some())
            + usize::from(self.performer.dcs_capture.is_some())
            + usize::from(matches!(self.raw_osc, Some(RawOsc::Iterm2 { .. })))
    }

    /// Whether an image or an OSC payload, such as a clipboard packet, is still arriving. A few more bytes can
    /// complete it, and then the caller decodes all of it.
    #[must_use]
    pub fn payload_open(&self) -> bool {
        self.raw_osc.is_some() || self.live_capture_count() > 0
    }
}

#[cfg(test)]
#[path = "vt_capture_tests.rs"]
mod vt_capture_tests;
