//! Kitty graphics command keys: the subset SonicTerm accepts, and the reply format.
//!
//! A kitty graphics APC is `ESC _ G <key=value,...> [; <base64 payload>] ESC \`. This module turns
//! the control section into a typed [`KittyCommand`] and formats the `ESC _ G i=...;OK ESC \`
//! replies. Staging the payload and reassembling chunks belongs to the stream layer; decoding
//! pixels and placing them belongs to the host.

/// What a kitty graphics command asks for (`a=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KittyAction {
    /// `a=t`: store the image without displaying it. The protocol default.
    #[default]
    Transmit,
    /// `a=T`: store the image and display it.
    TransmitAndDisplay,
    /// `a=q`: check that the image would load, storing nothing.
    Query,
    /// `a=p`: display an image transmitted earlier.
    Place,
    /// `a=d`: delete images or placements.
    Delete,
}

/// How the payload reaches the terminal (`t=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KittyMedium {
    /// `t=d`: the payload is the image data. The protocol default.
    #[default]
    Direct,
    /// `t=f`: a base64 path to a regular file.
    File,
    /// `t=t`: a base64 path to a temporary image consumed after reading.
    TempFile,
    /// `t=s`: shared memory is unsupported.
    Refused,
}

/// Which images a delete command removes (`d=`), for the selectors this subset supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittyDelete {
    /// `d=a`: remove every placement on the screen, keeping the data. The protocol default.
    Visible,
    /// `d=A`: also free the data of an image left without a placement.
    VisibleFree,
    /// `d=i`: remove the image's placements, keeping its data.
    ById,
    /// `d=I`: remove the image's placements and free its data once nothing places it.
    ByIdFree,
    /// `d=n`: remove placements of the most recent transmission for a number.
    ByNumber,
    /// `d=N`: also release its pixels when no placements remain.
    ByNumberFree,
    /// Any other selector, ignored by this subset.
    Unsupported,
}

/// A parsed kitty graphics control section.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct KittyCommand {
    /// The requested action.
    pub action: KittyAction,
    /// The transmission medium.
    pub medium: KittyMedium,
    /// Pixel format: 24 (RGB), 32 (RGBA) or 100 (PNG). Defaults to 32.
    pub format: u32,
    /// File range length or maximum inflated PNG length in bytes (`S`).
    pub size: u32,
    /// Byte offset from the start of a file (`O`).
    pub offset: u32,
    /// Direct data is zlib-compressed (`o=z`).
    pub compressed: bool,
    /// Whether more chunks follow (`m=1`).
    pub more: bool,
    /// Reply suppression: 0 all replies, 1 errors only, 2 none.
    pub quiet: u8,
    /// Whether `q` was given, so a later chunk's explicit `q=0` can restore replies.
    pub quiet_set: bool,
    /// Client image id (`i=`); 0 when absent.
    pub image_id: u32,
    /// Image number (`I=`); several distinct transmissions can share a number.
    pub image_number: u32,
    /// Placement id (`p=`); 0 when absent.
    pub placement_id: u32,
    /// Raw image width in pixels (`s=`), for formats 24 and 32.
    pub width_px: u32,
    /// Raw image height in pixels (`v=`), for formats 24 and 32.
    pub height_px: u32,
    /// Source pixels `[x, y, w, h]`; a zero extent reaches the corresponding edge.
    pub source_rect: [u32; 4],
    /// Placement width in cells (`c=`); 0 when absent.
    pub cols: u32,
    /// Placement height in cells (`r=`); 0 when absent.
    pub rows: u32,
    /// Virtual placement drawn through Unicode placeholders (`U=1`).
    pub virtual_placement: bool,
    /// Leave the cursor where it is after displaying the image (`C=1`).
    pub no_cursor_move: bool,
    /// Delete selector, for `a=d`. `None` means kitty's default, `a`.
    pub delete: Option<KittyDelete>,
    /// Whether the command carried only `m` and `q` keys, so it can continue an open transfer.
    pub continuation_only: bool,
}

/// Why a control section was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittyCommandError {
    /// A key had a value outside its domain, or both image addressing keys were given.
    Invalid,
    /// A value this subset does not implement: unknown compression (`o=`) or an action outside `t,T,q,p,d`.
    Unsupported,
}

impl KittyCommandError {
    /// The kitty error code and message carried in a reply.
    #[must_use]
    pub fn reply_message(self) -> &'static str {
        match self {
            Self::Invalid => "EINVAL:invalid command",
            Self::Unsupported => "ENOTSUPPORTED:unsupported command",
        }
    }
}

/// The value of a numeric key, or an invalid-command error.
fn number(value: &[u8]) -> Result<u32, KittyCommandError> {
    if value.is_empty() || value.len() > 10 || !value.iter().all(u8::is_ascii_digit) {
        // When: value is empty, too long for u32 or not all digits, it is outside every numeric key's domain.
        return Err(KittyCommandError::Invalid);
    }
    std::str::from_utf8(value)
        .ok()
        .and_then(|digits| digits.parse().ok())
        .ok_or(KittyCommandError::Invalid)
}

/// The value of a small enumerated key, `0..=max`, or an invalid-command error.
fn flag(value: &[u8], max: u8) -> Result<u8, KittyCommandError> {
    let parsed = number(value)?;
    u8::try_from(parsed).ok().filter(|flag| *flag <= max).ok_or(KittyCommandError::Invalid)
}

impl KittyCommand {
    /// Parse a control section: the bytes after `G` and before `;` or the terminator.
    ///
    /// Unknown keys are ignored, as kitty does, so a newer client's extra keys do not break it.
    /// The transmission medium is parsed even when refused, so the caller can answer it and
    /// swallow the payload.
    pub fn parse(control: &[u8]) -> Result<Self, KittyCommandError> {
        let mut command = Self { format: 32, continuation_only: true, ..Self::default() };
        let mut saw_key = false;
        let mut saw_id = false;
        let mut saw_number = false;
        for pair in control.split(|byte| *byte == b',').filter(|pair| !pair.is_empty()) {
            let Some((key, value)) = super::split_once_byte(pair, b'=') else {
                // When: pair has no `=`, it is not a key=value item.
                return Err(KittyCommandError::Invalid);
            };
            saw_key = true;
            // Any key other than m or q means this chunk starts a command rather than continuing one.
            if !matches!(key, b"m" | b"q") {
                command.continuation_only = false;
            }
            match key {
                b"a" => {
                    // When: key is a, value selects the action; animation and composition actions are refused.
                    command.action = match value {
                        b"t" => KittyAction::Transmit,
                        b"T" => KittyAction::TransmitAndDisplay,
                        b"q" => KittyAction::Query,
                        b"p" => KittyAction::Place,
                        b"d" => KittyAction::Delete,
                        _ => {
                            // When: value names an animation or composition action, this subset does not implement it.
                            return Err(KittyCommandError::Unsupported);
                        }
                    }
                }
                b"t" => {
                    // When: key is t, value selects the medium; the host alone materializes files.
                    command.medium = match value {
                        b"d" => KittyMedium::Direct,
                        b"f" => KittyMedium::File,
                        b"t" => KittyMedium::TempFile,
                        b"s" => KittyMedium::Refused,
                        _ => {
                            // When: value is no medium kitty defines, the command is malformed.
                            return Err(KittyCommandError::Invalid);
                        }
                    }
                }
                b"f" => {
                    // When: key is f, value must name RGB (24), RGBA (32) or PNG (100).
                    command.format = number(value)?;
                    if !matches!(command.format, 24 | 32 | 100) {
                        // When: the format number matches none of 24, 32 or 100, nothing here can decode it.
                        return Err(KittyCommandError::Invalid);
                    }
                }
                b"S" => command.size = number(value)?,
                b"O" => command.offset = number(value)?,
                b"o" if value == b"z" => command.compressed = true,
                b"o" => {
                    // When: key o names an unknown codec, the payload cannot be interpreted as raw bytes.
                    return Err(KittyCommandError::Unsupported);
                }
                b"m" => command.more = flag(value, 1)? == 1,
                b"q" => {
                    // The value is recorded and marked explicit, so chunk merging can tell q=0 from no q.
                    command.quiet = flag(value, 2)?;
                    command.quiet_set = true;
                }
                b"i" => {
                    saw_id = true;
                    command.image_id = number(value)?;
                }
                b"I" => {
                    saw_number = true;
                    command.image_number = number(value)?;
                }
                b"p" => command.placement_id = number(value)?,
                b"s" => command.width_px = number(value)?,
                b"v" => command.height_px = number(value)?,
                b"x" => command.source_rect[0] = number(value)?,
                b"y" => command.source_rect[1] = number(value)?,
                b"w" => command.source_rect[2] = number(value)?,
                b"h" => command.source_rect[3] = number(value)?,
                b"c" => command.cols = number(value)?,
                b"r" => command.rows = number(value)?,
                b"U" => command.virtual_placement = flag(value, 1)? == 1,
                b"C" => command.no_cursor_move = flag(value, 1)? == 1,
                b"d" => {
                    command.delete = Some(match value {
                        b"a" => KittyDelete::Visible,
                        b"A" => KittyDelete::VisibleFree,
                        b"i" => KittyDelete::ById,
                        b"I" => KittyDelete::ByIdFree,
                        b"n" => KittyDelete::ByNumber,
                        b"N" => KittyDelete::ByNumberFree,
                        _ => KittyDelete::Unsupported,
                    })
                }
                _ => {
                    // When: key is not one this subset reads, it is ignored as kitty ignores unknown keys.
                }
            }
        }
        if saw_id && saw_number {
            // When: saw_id and saw_number are both true, the command names two incompatible address forms.
            return Err(KittyCommandError::Invalid);
        }
        if command.compressed
            && (matches!(command.medium, KittyMedium::File | KittyMedium::TempFile)
                || (command.format == 100 && command.size == 0))
        {
            // When: compressed data names a file or PNG has no size bound, refuse the entire command.
            return Err(KittyCommandError::Invalid);
        }
        command.continuation_only &= saw_key;
        Ok(command)
    }

    /// This command as canonical control text, which [`Self::parse`] reads back to an equal
    /// command (apart from `m`, which is the stream's business, and `continuation_only`).
    ///
    /// The stream hands the host this text rather than the raw section, so its size is fixed
    /// however many chunks a transfer had.
    #[must_use]
    pub fn control_text(&self) -> String {
        let action = match self.action {
            KittyAction::Transmit => 't',
            KittyAction::TransmitAndDisplay => 'T',
            KittyAction::Query => 'q',
            KittyAction::Place => 'p',
            KittyAction::Delete => 'd',
        };
        let (key, address) = if self.image_number != 0 {
            ('I', self.image_number)
        } else {
            // When: image_number is absent, retain the explicit or anonymous id.
            ('i', self.image_id)
        };
        let mut text = format!(
            "a={action},f={},{key}={address},p={},s={},v={},c={},r={},U={},q={}",
            self.format,
            self.placement_id,
            self.width_px,
            self.height_px,
            self.cols,
            self.rows,
            u8::from(self.virtual_placement),
            self.quiet,
        );
        match self.medium {
            KittyMedium::Direct => {
                // When: medium is Direct, the protocol default needs no extra header bytes.
            }
            KittyMedium::File => text.push_str(",t=f"),
            KittyMedium::TempFile => text.push_str(",t=t"),
            KittyMedium::Refused => text.push_str(",t=s"),
        }
        if self.size != 0 || self.offset != 0 {
            text.push_str(&format!(",S={},O={}", self.size, self.offset));
        }
        if self.compressed {
            text.push_str(",o=z");
        }
        if self.source_rect != [0; 4] {
            let [left, top, width, height] = self.source_rect;
            text.push_str(&format!(",x={left},y={top},w={width},h={height}"));
        }
        // C=1 is written only when set, so every other command's text is unchanged.
        if self.no_cursor_move {
            text.push_str(",C=1");
        }
        // A delete selector is written back so the host reads the same deletion.
        if let Some(delete) = self.delete {
            text.push_str(match delete {
                KittyDelete::Visible => ",d=a",
                KittyDelete::VisibleFree => ",d=A",
                KittyDelete::ById => ",d=i",
                KittyDelete::ByIdFree => ",d=I",
                KittyDelete::ByNumber => ",d=n",
                KittyDelete::ByNumberFree => ",d=N",
                KittyDelete::Unsupported => ",d=x",
            });
        }
        text
    }

    /// For a delete of every visible placement, whether it also frees the images' data.
    #[must_use]
    pub fn deletes_visible(&self) -> Option<bool> {
        match self.delete {
            _ if self.action != KittyAction::Delete => None,
            None | Some(KittyDelete::Visible) => Some(false),
            Some(KittyDelete::VisibleFree) => Some(true),
            Some(_) => None,
        }
    }

    /// Whether this command's payload is image data the stream must stage.
    #[must_use]
    pub fn carries_image(&self) -> bool {
        matches!(
            self.action,
            KittyAction::Transmit | KittyAction::TransmitAndDisplay | KittyAction::Query
        )
    }

    /// A command carrying the image address, action and quiet level a malformed control section names,
    /// so the client can still be told it was rejected. Keys that do not parse are skipped.
    #[must_use]
    pub fn reply_target(control: &[u8]) -> Self {
        let mut target = Self::default();
        for pair in control.split(|byte| *byte == b',') {
            match super::split_once_byte(pair, b'=') {
                Some((b"i", value)) => target.image_id = number(value).unwrap_or(0),
                Some((b"I", value)) => target.image_number = number(value).unwrap_or(0),
                Some((b"a", b"q")) => target.action = KittyAction::Query,
                Some((b"q", value)) => target.quiet = flag(value, 2).unwrap_or(0),
                _ => {
                    // When: the pair is any other key or malformed, it does not address the reply.
                }
            }
        }
        // A malformed pair of addresses is answered using only the explicit id.
        if target.image_id != 0 {
            target.image_number = 0;
        }
        target
    }

    /// Format a reply with the available image address. Deletes and idless queries are silent.
    #[must_use]
    pub fn reply(&self, message: &str) -> Option<Vec<u8>> {
        if self.action == KittyAction::Delete
            || (self.image_id == 0 && (self.image_number == 0 || self.action == KittyAction::Query))
            || self.quiet >= 2
            || (self.quiet == 1 && message == "OK")
        {
            // When: action, address or quiet level suppresses a reply, no APC is sent.
            return None;
        }
        let mut reply = if self.image_id == 0 {
            format!("\x1b_GI={}", self.image_number)
        } else {
            // When: image_id is known, put it first even if the reply also includes a number.
            format!("\x1b_Gi={}", self.image_id)
        };
        if self.image_id != 0 && self.image_number != 0 {
            reply.push_str(&format!(",I={}", self.image_number));
        }
        // A set placement id is echoed so the client can match the reply.
        if self.placement_id != 0 {
            reply.push_str(&format!(",p={}", self.placement_id));
        }
        reply.push(';');
        reply.push_str(message);
        reply.push_str("\x1b\\");
        Some(reply.into_bytes())
    }
}

#[cfg(test)]
#[path = "vt_kitty_tests.rs"]
mod vt_kitty_tests;
