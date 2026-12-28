//! The two status queries sent as DCS strings: DECRQSS (`DCS $ q`), which asks for a setting, and
//! XTGETTCAP (`DCS + q`), which asks for terminfo capabilities by their hexadecimal names.

use crate::vt::*;
use std::fmt::Write as _;

/// The longest status query read; a longer one is refused whole. A client's full capability list
/// fits, and the answer to any list of this length fits one reply batch.
const MAX_STATUS_QUERY_BYTES: usize = 256;

/// The capabilities XTGETTCAP answers: a terminfo or termcap name and its value, absent for a
/// boolean. They hold for every pane, so an answer never depends on program output.
const CAPABILITIES: [(&str, Option<&str>); 13] = [
    ("TN", Some("xterm-256color")),
    ("name", Some("xterm-256color")),
    ("Co", Some("256")),
    ("colors", Some("256")),
    ("RGB", Some("8/8/8")),
    ("Tc", None),
    ("bce", None),
    ("Su", None),
    ("Ms", Some("\x1b]52;%p1%s;%p2%s\x1b\\")),
    // DECSCUSR 0 restores the configured cursor, whatever its shape.
    ("Se", Some("\x1b[0 q")),
    ("Ss", Some("\x1b[%p1%d q")),
    ("Smulx", Some("\x1b[4:%p1%dm")),
    ("Setulc", Some("\x1b[58:2:%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm")),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueryKind {
    Setting,
    Capabilities,
}

/// A status query in flight, held in place until its terminator.
#[derive(Clone, Copy)]
pub(in crate::vt) struct StatusQuery {
    kind: QueryKind,
    payload: [u8; MAX_STATUS_QUERY_BYTES],
    payload_len: usize,
    /// Cleared by a parameter, an unexpected byte or a payload past the bound.
    valid: bool,
}

impl StatusQuery {
    fn push(&mut self, byte: u8) {
        match self.payload.get_mut(self.payload_len) {
            Some(slot) => {
                *slot = byte;
                self.payload_len += 1;
            }
            None => self.valid = false,
        }
    }

    /// The bytes asked for, or `None` when the query is refused whole.
    fn request(&self) -> Option<&[u8]> {
        self.valid.then(|| &self.payload[..self.payload_len])
    }
}

/// `text` as upper-case hexadecimal, the form xterm answers in.
fn hex(text: &str) -> String {
    text.bytes().fold(String::with_capacity(text.len() * 2), |mut hex, byte| {
        let _ = write!(hex, "{byte:02X}");
        hex
    })
}

impl Performer {
    /// Start reading the status query a DCS with final byte `q` opens; Sixel, which has no
    /// intermediate, is not one.
    pub(in crate::vt) fn begin_status_query(&mut self, params: &Params, intermediates: &[u8]) {
        let kind = match intermediates {
            b"$" => QueryKind::Setting,
            b"+" => QueryKind::Capabilities,
            _ => {
                // When: intermediates name no status query, the DCS has another owner.
                return;
            }
        };
        let mut header = params.iter();
        let no_parameters =
            header.next().is_none_or(|value| value == [0]) && header.next().is_none();
        self.decrqss = Some(StatusQuery {
            kind,
            payload: [0; MAX_STATUS_QUERY_BYTES],
            payload_len: 0,
            valid: no_parameters,
        });
    }

    /// Add one payload byte to the status query in flight, if there is one.
    pub(in crate::vt) fn put_status_query(&mut self, byte: u8) {
        if let Some(query) = self.decrqss.as_mut() {
            query.push(byte);
        }
    }

    /// Drop the status query in flight, DECRQSS or XTGETTCAP, without an answer.
    pub(in crate::vt) fn clear_decrqss(&mut self) {
        self.decrqss = None;
        self.decrqss_awaiting_backslash = false;
    }

    /// Watch for the end of a status query, which vte reports before the byte after ESC proves it.
    pub(in crate::vt) fn observe_decrqss_terminator(&mut self, byte: u8) {
        let Some(query) = self.decrqss.as_mut() else {
            // When: decrqss is absent, ordinary escape and media handling retain byte ownership.
            return;
        };
        let complete = if self.decrqss_awaiting_backslash {
            byte == b'\\'
        } else {
            // When: decrqss_awaiting_backslash is false, distinguish payload from cancellation or the start of ST.
            match byte {
                0x9c => true,
                0x1b => {
                    // When: byte is ESC, only the next byte tells ST from another sequence.
                    self.decrqss_awaiting_backslash = true;
                    return;
                }
                0x18 | 0x1a => false,
                _ => {
                    // When: byte is payload, one that vte drops still invalidates the query.
                    query.valid &= byte < 0x7f;
                    return;
                }
            }
        };
        let query = self.decrqss.take();
        self.clear_decrqss();
        if let Some(query) = query.filter(|_| complete) {
            // A complete query is answered or refused; a cancelled one is silent.
            self.answer_status_query(&query);
        }
    }

    fn answer_status_query(&self, query: &StatusQuery) {
        match (query.kind, query.request()) {
            (QueryKind::Setting, Some(b"m")) => self.reply_current_sgr(),
            (QueryKind::Setting, Some(b" q")) => {
                self.reply(format!("\x1bP1$r{} q\x1b\\", self.cursor_style_value()).as_bytes());
            }
            (QueryKind::Setting, Some(b"r")) => {
                let (top, bottom) = self.effective_scroll_region();
                let margins = format!("\x1bP1$r{};{}r\x1b\\", top + 1, bottom + 1);
                self.reply(margins.as_bytes());
            }
            // Unsupported selectors must not invent a status string.
            (QueryKind::Setting, _) => self.reply(b"\x1bP0$r\x1b\\"),
            (QueryKind::Capabilities, Some(names)) => {
                let answers: String =
                    names.split(|byte| *byte == b';').map(capability_answer).collect();
                self.reply(answers.as_bytes());
            }
            (QueryKind::Capabilities, None) => self.reply(b"\x1bP0+r\x1b\\"),
        }
    }

    /// The DECSCUSR value of the program's cursor request; 0 is the configured cursor.
    fn cursor_style_value(&self) -> u8 {
        use sonicterm_types::CursorRequestShape;
        self.cursor_request.map_or(0, |request| {
            let blinking = match request.shape {
                CursorRequestShape::Block => 1,
                CursorRequestShape::Underline => 3,
                CursorRequestShape::Bar => 5,
            };
            blinking + u8::from(request.steady)
        })
    }

    fn reply_current_sgr(&self) {
        // Fixed rendition fields bound this reply independently of request length.
        let mut reply = String::from("\x1bP1$r0");
        for (flag, code) in [(CellFlags::BOLD, 1), (CellFlags::DIM, 2), (CellFlags::ITALIC, 3)] {
            if self.flags.contains(flag) {
                // When: flags contains this rendition bit, include its SGR code after the reset prefix.
                let _ = write!(reply, ";{code}");
            }
        }
        if self.flags.contains(CellFlags::UNDERLINE) {
            // When: UNDERLINE is active, preserve its exact style in the colon-form SGR selector.
            let style = match self.underline_style {
                UnderlineStyle::Single => 1,
                UnderlineStyle::Double => 2,
                UnderlineStyle::Curly => 3,
                UnderlineStyle::Dotted => 4,
                UnderlineStyle::Dashed => 5,
            };
            let _ = write!(reply, ";4:{style}");
        }
        for (flag, code) in [
            (CellFlags::BLINK, 5),
            (CellFlags::INVERSE, 7),
            (CellFlags::HIDDEN, 8),
            (CellFlags::STRIKETHROUGH, 9),
            (CellFlags::OVERLINE, 53),
        ] {
            if self.flags.contains(flag) {
                // When: flags contains this rendition bit, include its SGR code after the reset prefix.
                let _ = write!(reply, ";{code}");
            }
        }
        for (code, color) in
            [(38, self.fg), (48, self.bg), (58, self.underline_color.unwrap_or(Color::Default))]
        {
            // String formatting is infallible; default colors are already represented by SGR 0.
            match color {
                Color::Default => {
                    // When: color is Default, the leading SGR reset already selects it.
                }
                Color::Indexed(index) => {
                    // When: color is Indexed, report its palette index rather than resolving it to RGB.
                    let _ = write!(reply, ";{code};5;{index}");
                }
                Color::Rgb(red, green, blue) => {
                    // When: color is Rgb, preserve all three truecolor components.
                    let _ = write!(reply, ";{code};2;{red};{green};{blue}");
                }
            }
        }
        reply.push_str("m\x1b\\");
        self.reply(reply.as_bytes());
    }
}

/// The answer to one hexadecimal capability name, which it repeats as it was sent.
fn capability_answer(sent: &[u8]) -> String {
    let name = std::str::from_utf8(sent).unwrap_or_default();
    let known = CAPABILITIES.iter().find(|(known, _)| hex(known).eq_ignore_ascii_case(name));
    match known {
        Some((_, Some(value))) => format!("\x1bP1+r{name}={}\x1b\\", hex(value)),
        Some((_, None)) => format!("\x1bP1+r{name}\x1b\\"),
        None => {
            // Only a well-formed name goes back, so output cannot make the terminal type its text.
            let hexadecimal =
                name.len().is_multiple_of(2) && name.bytes().all(|byte| byte.is_ascii_hexdigit());
            format!("\x1bP0+r{}\x1b\\", if hexadecimal { name } else { "" })
        }
    }
}

#[cfg(test)]
#[path = "vt_queries_tests.rs"]
mod vt_queries_tests;
