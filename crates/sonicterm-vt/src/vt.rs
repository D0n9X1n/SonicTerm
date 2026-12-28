//! VT/ANSI parser. The `vte` crate (the lexer alacritty also uses) tokenizes
//! the byte stream; this module turns its callbacks into mutations of a
//! [`sonicterm_grid::grid::Grid`], replies to terminal queries, and
//! [`VtEvent`]s for the application.
//!
//! It owns escape-sequence dispatch, terminal mode state, the reply path, and
//! size-bounded capture of media payloads (Sixel, kitty graphics, and iTerm2
//! inline images). Untrusted sequences and payloads are held to fixed byte
//! ceilings. The supported protocols and their user-visible behavior are
//! listed in the tracked `wiki/Terminal-IO-and-VT.md` page rather than
//! restated here, so the list lives in one place.

use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use crossbeam_channel::Sender;
use sonicterm_grid::{
    grid::{Cell, CellFlags, Color, Grid, Pos, PromptRedraw, SemanticMode, UnderlineStyle},
    hyperlink::{HyperlinkId, HyperlinkRegistry, MAX_HYPERLINK_CLIENT_ID_BYTES},
};
// Governor accounting type, consumed rather than republished.
use sonicterm_types::ResourceAmount;
use vte::{Params, Perform};

mod kitty_notify;
mod program;
mod staging;

pub use kitty_notify::NotifyOccasion;
pub use program::{ProgressReport, ProgressState, MAX_NOTIFY_BYTES};
use staging::StagingReservation;
pub use staging::{
    CaptureStagingPool, GUARANTEED_CONCURRENT_CAPTURES, MAX_PROCESS_CAPTURE_STAGING_BYTES,
    MIN_CAPTURE_STAGING_BYTES,
};
pub use vt_clipboard::{
    ClipboardInbox, ClipboardKinds, ClipboardPhase, MAX_CLIPBOARD_CHUNK_BYTES,
    MAX_CLIPBOARD_INBOX_SECTION_BYTES, MAX_CLIPBOARD_KINDS_BYTES,
};

/// Terminal identity reported in answer to CSI > q (XTVERSION): `SonicTerm`
/// followed by the crate's release version, which the workspace sets.
pub const SONIC_VERSION: &str = concat!("SonicTerm ", env!("CARGO_PKG_VERSION"));

/// The XTVERSION reply text: `kitty` followed by [`SONIC_VERSION`].
///
/// Clients such as Claude Code send kitty graphics only when the reply is `kitty` or starts with
/// `kitty `. The word names the graphics protocol SonicTerm answers; no kitty version is claimed.
pub const XTVERSION_REPLY: &str = concat!("kitty SonicTerm ", env!("CARGO_PKG_VERSION"));

/// What the newest OSC 133 shell marker said about the shell now running in a pane. This is the
/// marker's authentication as observed, not proof of which program is running: a nested shell or
/// an SSH session sends markers without the pane's token, and those make the state `Unverified`.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum ShellIntegrationState {
    /// No shell marker has arrived.
    #[default]
    None,
    /// The newest marker carried the pane's shell token.
    Verified,
    /// The newest marker carried no valid token: admitted unauthenticated, or dropped because the
    /// pane is latched (a nested shell, SSH, or a program printing markers).
    Unverified,
}

impl ShellIntegrationState {
    /// The state's spelling in MCP results.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Verified => "verified",
            Self::Unverified => "unverified",
        }
    }
}

/// Current DEC mouse tracking mode selected by the terminal application.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum MouseTracking {
    /// Mouse tracking is disabled.
    #[default]
    Off,
    /// Report button presses and releases.
    Button,
    /// Report button events and motion while a button is held.
    ButtonMotion,
    /// Report button events and all pointer motion.
    AnyMotion,
}

/// The encoding of mouse reports a program selected with DECSET 1005, 1006, 1015 or 1016. Only one
/// is active: the last one set wins, and resetting any of them returns to X10.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum MouseFormat {
    /// `CSI M` and three bytes, each coordinate clamped to 223.
    #[default]
    X10,
    /// DECSET 1005: `CSI M`, the button byte, then each coordinate as UTF-8.
    Utf8,
    /// DECSET 1006: `CSI < Cb ; Cx ; Cy M`, lowercase `m` on release, one-based cells.
    Sgr,
    /// DECSET 1015: `CSI Cb+32 ; Cx ; Cy M` in decimal, one-based cells.
    Urxvt,
    /// DECSET 1016: the SGR form with zero-based pane pixels instead of cells.
    SgrPixels,
}

/// Terminal modes that route and encode host pointer events and decide focus reports.
///
/// Packed into one byte: the VT worker publishes it with one store, and handlers need no lock.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct PointerModes {
    tracking: MouseTracking,
    format: MouseFormat,
    is_alt: bool,
    application_cursor: bool,
    focus_reporting: bool,
}

/// Terminal modes that affect how host keyboard events are encoded for the PTY.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct KeyboardModes {
    application_cursor_keys: bool,
    application_keypad: bool,
    backarrow_key: bool,
    newline: bool,
    modify_other_keys: u8,
    win32_input: bool,
}

const KEYBOARD_PROTOCOL_EPOCH_MAX: u64 = (1 << 48) - 1;

/// Largest staging buffer a single capture may hold when it is the only one
/// in flight.
///
/// This is what a lone pane receiving a large image gets, unchanged: the
/// common case is one capture at a time, and it is not the case that needs
/// constraining.
/// Public so the app can derive the governor's per-pane backstop from the caps
/// the seams actually enforce, rather than restating a number that would then
/// need to be kept in agreement with this one.
pub const MAX_MEDIA_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Rejected OSC 8 links to skip after a sweep that freed nothing.
///
/// A sweep frees nothing only when every interned link is still on screen, in
/// which case the next link is no more likely to find garbage. Waiting this
/// many rejections bounds the scan to roughly one per that many links instead
/// of one per link, while still recovering as soon as content scrolls away.
const HYPERLINK_RECLAIM_BACKOFF_LINKS: u32 = 256;
const MAX_SEMANTIC_OSC_BYTES: usize = 16 * 1024;

/// Whether `code` is a program-state OSC (`9` or `777`) the raw capture owns.
fn is_program_osc(code: u16) -> bool {
    matches!(code, 9 | 99 | 777)
}

/// The program-state OSC number `prefix` names: digits then `;`, valued 9 or 777, leading zeros
/// included. The probe holds at most its own few bytes, so this costs nothing per output byte.
fn program_osc_number(prefix: &[u8]) -> Option<u16> {
    let (digits, b";") = prefix.split_at(prefix.len().checked_sub(1)?) else {
        // When: prefix does not end in `;`, the OSC number is not complete yet.
        return None;
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        // When: digits is empty or holds a non-digit, this is no OSC number.
        return None;
    }
    let value = digits.iter().fold(0u32, |value, digit| {
        value.saturating_mul(10).saturating_add(u32::from(digit - b'0'))
    });
    is_program_osc(u16::try_from(value).ok()?).then_some(value as u16)
}

/// The raw capture's whole-payload bound for `code`; a longer payload is refused whole.
fn raw_osc_cap(code: u16) -> usize {
    if is_program_osc(code) {
        MAX_NOTIFY_BYTES
    } else if vt_color::is_color_osc(code) {
        // When: code is a color request, its own bound applies.
        vt_color::color_osc_cap(code)
    } else if code == 22 {
        // When: code is a pointer-shape request, its own bound applies.
        vt_pointer_shape::MAX_POINTER_SHAPE_OSC_BYTES
    } else if code == 1337 {
        // When: code is an OSC 1337 `SetUserVar` payload, its own bound applies.
        vt_user_vars::MAX_USER_VAR_OSC_BYTES
    } else if code == 7501 {
        // When: code is an OSC 7501 program-status report, kitty's wire bound applies.
        vt_program_status::MAX_STATUS_BODY_BYTES
    } else {
        // When: code is a title, CWD, hyperlink or OSC 133 marker, the semantic bound applies.
        MAX_SEMANTIC_OSC_BYTES
    }
}
const MAX_ITERM2_METADATA_BYTES: usize = 1024;
const ITERM2_OSC_PREFIX: &[u8; 10] = b"1337;File=";
/// The OSC 1337 prefix whose whole payload the raw collector owns as user variables.
const USER_VAR_OSC_PREFIX: &[u8; 16] = b"1337;SetUserVar=";
/// The OSC 1337 prefix, matched in any ASCII case, whose whole payload the raw collector owns as a
/// working-directory report; its length fits the probe, which `USER_VAR_OSC_PREFIX` sizes.
const CURRENT_DIR_OSC_PREFIX: &[u8; 16] = b"1337;CurrentDir=";
/// Public for the same reason as [`MAX_MEDIA_PAYLOAD_BYTES`]: the backstop is
/// derived from the caps, not parallel to them.
pub const MAX_ESCAPE_SEQUENCE_BYTES: usize = 1024 * 1024;
/// The most heap one parser's persistent program metadata owns: its OSC 7501 records and OSC 1337
/// user variables. Public for the same reason: the pane backstop is derived from it.
pub const MAX_PROGRAM_METADATA_BYTES: usize =
    vt_program_status::MAX_PROGRAM_STATUS_BYTES + vt_user_vars::MAX_USER_VARS_BYTES;

/// Event surfaced to the host so it can update window chrome, clipboard, etc.
#[derive(Debug, Clone)]
pub enum VtEvent {
    /// OSC 133 — shell integration command lifecycle marker.
    Command(CommandEvent),
    /// OSC 0/2 — shell asked the terminal to update the window title.
    SetTitle(String),
    /// BEL (0x07) — audible/visual bell request from the shell.
    Bell,
    /// OSC 8 — enter (or exit, when `uri` is empty) a hyperlink span; cells
    /// emitted while active carry the interned id so the renderer can underline
    /// them and the input layer can resolve clicks back to a URI.
    Hyperlink {
        /// Optional `id=…` parameter so multiple discontiguous runs can share
        /// one logical link target.
        id: Option<String>,
        /// The target URI; empty string terminates the currently-active link.
        uri: String,
    },
    /// OSC 52 or OSC 1337 `Copy=:` — one stage of a clipboard stream. The encoded payload waits
    /// in [`Parser::clipboard_inbox`]; the event carries no payload bytes.
    ClipboardStream {
        /// The stream this stage belongs to.
        stream: u64,
        /// What happened to it.
        phase: ClipboardPhase,
    },
    /// OSC 5522 — one complete kitty clipboard packet. A valid packet's encoded payload waits in
    /// [`Parser::kitty_clipboard_inbox`] under `stream`; the event carries no payload bytes.
    KittyClipboard {
        /// The packet's id in the kitty inbox.
        stream: u64,
        /// What the packet asks.
        request: KittyClipboardRequest,
        /// Whether BEL ended the packet, so the reply ends with BEL too; otherwise ST.
        bel: bool,
    },
    /// Inline media protocol payload captured from the stream.
    ///
    /// SonicTerm surfaces this as typed data instead of silently discarding the
    /// escape sequence. Decoding/uploading it into the renderer is handled by
    /// higher layers.
    Media(MediaEvent),
    /// DEC private mode ?25 — host should show/hide the cursor.
    CursorVisibility(bool),
    /// DECSCUSR (`CSI Ps SP q`) or RIS changed the program's cursor request; `None` restores the
    /// configured cursor.
    CursorStyle(Option<sonicterm_types::CursorRequest>),
    /// OSC 9;4 — show this progress on the platform surfaces, or clear it on `None`.
    Progress(Option<ProgressReport>),
    /// OSC 9 text, OSC 777 `notify`, or a completed OSC 99 notification, whole and unsanitized;
    /// a notification past [`MAX_NOTIFY_BYTES`] is refused, never cut.
    Notify {
        /// The OSC 777 or OSC 99 title; OSC 9 has none.
        title: Option<String>,
        /// The text.
        body: String,
        /// The OSC 99 id, which replaces a shown notification with the same id from this pane.
        id: Option<String>,
        /// When the program asked for it to show; OSC 9 and 777 are always shown.
        occasion: NotifyOccasion,
    },
    /// RIS reset the terminal, so program-reported state (progress) is cleared.
    ProgramStateReset,
    /// A batch changed the pane's OSC 7501 records; the summary is the batch's last state.
    ProgramStatus(StatusSummary),
}

/// One in-flight media capture and its claim on a staging pool.
///
/// Deliberately not `Clone`: a copy would duplicate `data`, while a cloned
/// reservation claims only a fresh floor share, so the copy could hold staged
/// bytes no pool granted.
#[derive(Debug)]
struct MediaCapture {
    protocol: MediaProtocol,
    metadata: String,
    data: Vec<u8>,
    truncated: bool,
    /// Every byte offered to this capture, including those refused after the
    /// budget was reached.
    ///
    /// Distinct from `data.len()`, which stops advancing once the capture is
    /// full. A host watching for a stalled transfer needs to see that bytes
    /// are still arriving even when none of them are being kept.
    seen: usize,
    /// Set once the growth pool has refused this capture, so a full capture
    /// stops asking on every subsequent byte.
    growth_exhausted: bool,
    /// This capture's claim on its parser's staging pool, released when the
    /// capture is dropped or destructured into an event.
    reservation: StagingReservation,
}

/// Inline-media escape protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaProtocol {
    /// Sixel graphics payload from `DCS ... q`.
    Sixel,
    /// iTerm2 `OSC 1337 ; File=... : <base64>` inline file/image payload.
    Iterm2File,
    /// Kitty graphics payload from `APC G...`.
    Kitty,
}

/// Captured media payload plus protocol metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaEvent {
    /// Protocol that produced this payload.
    pub protocol: MediaProtocol,
    /// Cursor row when the media sequence completed.
    pub row: u16,
    /// Cursor column when the media sequence completed.
    pub col: u16,
    /// Protocol-specific metadata before the binary/base64 payload. For Kitty
    /// this is the comma-separated control section; for iTerm2 this is the
    /// `File=...` attribute section; for Sixel this is currently empty.
    pub metadata: String,
    /// Raw protocol payload bytes, capped at 16 MiB to keep untrusted PTY output
    /// from growing memory without bound.
    ///
    /// Always the whole payload the sequence carried. A payload that could not
    /// be staged whole is not dispatched at all — see
    /// [`Parser::cancel_capture`] for why a fragment is worse than nothing —
    /// so a consumer never has to ask whether what it received is complete.
    pub data: Vec<u8>,
    /// The grid's [`Grid::lines_scrolled`] when the sequence completed, so the host can move an
    /// image anchored at `row` up with the text it was drawn beside as the screen scrolls.
    pub scroll_mark: u64,
}

/// Command lifecycle events surfaced from OSC 133 shell-integration markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandEvent {
    /// Prompt started (`OSC 133 ; A`).
    PromptStart,
    /// Prompt ended and editable input began (`OSC 133 ; B`).
    PromptEnd,
    /// Command execution started (`OSC 133 ; C`).
    CmdStart,
    /// Command ended, optionally with an exit code (`OSC 133 ; D ; <code>`).
    CmdEnd(Option<u8>),
}

/// Host-aware working directory reported through OSC 7.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Osc7Cwd {
    /// URI authority from `file://authority/path`; empty for local shorthand.
    pub authority: String,
    /// Percent-decoded filesystem path.
    pub path: String,
    /// Whether `path` is a URI path (any OSC 7, or a `file://` or `kitty-shell-cwd://` URI from any
    /// source), which may write a Windows drive after a separator (`/C:/x`); a bare 9;9 path is not.
    pub uri_path: bool,
}

/// Synchronized output (DEC private mode 2026) as the parser holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncState {
    /// Whether the application has an update open (`CSI ? 2026 h`).
    pub set: bool,
    /// Count of reset-to-set transitions; a repeated set keeps the current epoch.
    pub epoch: u64,
    /// Count of set-to-reset transitions, by `CSI ? 2026 l` or RIS; it never decreases.
    pub resets: u64,
}

/// Streaming `vte::Parser` with a performer that owns the grid and current SGR attributes.
pub struct Parser {
    inner: vte::Parser,
    performer: Performer,
    facts_bytes: std::sync::OnceLock<Arc<std::sync::atomic::AtomicUsize>>,
    frozen_links: std::cell::RefCell<Vec<std::sync::Weak<vt_display::FrozenLinks>>>,
    /// The kitty APC in flight: its bounded control section and, for an image, its payload.
    apc_scratch: Option<Box<vt_kitty_stream::ApcScratch>>,
    /// Set when a kitty event needs the host's reply, or the clipboard inboxes reach their
    /// section bound, ending the advance prefix after it.
    kitty_yield: bool,
    pending_esc: bool,
    raw_osc: Option<RawOsc>,
    /// Encoded clipboard chunks waiting for the host.
    clipboard_inbox: Arc<ClipboardInbox>,
    /// The id the last clipboard stream took.
    clipboard_streams: u64,
    /// Encoded OSC 5522 payloads waiting for the host, one chunk per packet.
    kitty_clipboard_inbox: Arc<ClipboardInbox>,
    /// The id the last OSC 5522 packet took.
    kitty_clipboard_streams: u64,
    iterm2_metadata: [u8; MAX_ITERM2_METADATA_BYTES],
    iterm2_metadata_len: usize,
    escape_bytes_in_flight: usize,
    discarding_oversized_escape: bool,
    discard_escape_pending_esc: bool,
    /// Let a newline end the discard, used only when the discard was started
    /// by [`Parser::cancel_capture`].
    ///
    /// A cancelled transfer's sender is never told, so its tail keeps
    /// arriving and has to be swallowed. But a sender that *died* rather than
    /// stalled sends no terminator at all, and an unbounded discard would eat
    /// the shell's next prompt forever. Media payloads carry no newline —
    /// base64 has none, and Sixel breaks lines with `-` — while shell output
    /// is full of them, so a newline is the signal that the bytes now arriving
    /// belong to the user rather than to the abandoned transfer.
    discard_exits_on_newline: bool,
    escape_family: EscapeFamily,
    /// The cell size in pixels the host last reported, which sizes a kitty placement given without
    /// `c` or `r`; `None` until the host reports one.
    cell_px: Option<(f32, f32)>,
}

/// SonicTerm-side OSC capture for sequences that vte cannot retain under the
/// protocol's own bound or expose whole through its public callback.
enum RawOsc {
    /// Checking a bounded OSC prefix before choosing vte or media ownership.
    Probe { content: [u8; USER_VAR_OSC_PREFIX.len()], content_len: u8 },
    /// Complete title, CWD, hyperlink, program-state (`9`, `777`, `7501`), color request or
    /// OSC 1337 `SetUserVar` or `CurrentDir` payload, independent of vte's parameter count.
    Semantic { code: u16, content: Vec<u8>, pending_esc: bool },
    /// Streaming an iTerm2 file payload through the parser's staging reservation.
    Iterm2 { capture: MediaCapture, metadata_done: bool, pending_esc: bool },
    /// Streaming an OSC 52 or OSC 1337 `Copy=:` payload to the clipboard inbox.
    Clipboard(Box<vt_clipboard::ClipboardCollector>),
    /// Collecting one whole OSC 5522 packet, held until its terminator.
    KittyClipboard(Box<vt_kitty_clipboard::KittyClipboardCollector>),
    /// Swallowing the rest of a refused over-cap `Semantic` payload through the same terminators
    /// an accepted one ends on, retaining nothing; `pending_esc` holds an ESC that may start ST.
    Refused { pending_esc: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EscapeFamily {
    Ground,
    Esc,
    EscIntermediate,
    Csi,
    Osc,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsIgnore,
    DcsPassthrough,
    String,
}

impl Parser {
    /// Build a parser bound to `grid`, with no upstream reply channel — DSR /
    /// XTVERSION queries will be silently dropped. Captures stage in
    /// [`CaptureStagingPool::process_default`].
    pub fn new(grid: Grid) -> Self {
        Self::with_performer(Performer::new(grid, None, CaptureStagingPool::process_default()))
    }

    /// Construct a parser that can send replies (DSR, DA, XTVERSION, focus
    /// reporting) back to the pty via the given channel. Captures stage in
    /// [`CaptureStagingPool::process_default`].
    pub fn new_with_reply(grid: Grid, reply_tx: Sender<Vec<u8>>) -> Self {
        Self::with_performer(Performer::new(
            grid,
            Some(reply_tx),
            CaptureStagingPool::process_default(),
        ))
    }

    /// Construct a parser whose media captures stage in `staging_pool` rather
    /// than [`CaptureStagingPool::process_default`], with an optional reply
    /// channel.
    ///
    /// For tests: a private pool keeps a test's admission and accounting
    /// measurements free of captures that sibling tests hold elsewhere.
    pub fn new_with_staging_pool(
        grid: Grid,
        reply_tx: Option<Sender<Vec<u8>>>,
        staging_pool: Arc<CaptureStagingPool>,
    ) -> Self {
        Self::with_performer(Performer::new(grid, reply_tx, staging_pool))
    }

    /// Wrap `performer` in a parser whose capture and escape state starts at ground.
    fn with_performer(performer: Performer) -> Self {
        Self {
            inner: vte::Parser::new(),
            performer,
            facts_bytes: Default::default(),
            frozen_links: Default::default(),
            apc_scratch: None,
            kitty_yield: false,
            pending_esc: false,
            raw_osc: None,
            clipboard_inbox: Arc::default(),
            clipboard_streams: 0,
            kitty_clipboard_inbox: Arc::default(),
            kitty_clipboard_streams: 0,
            iterm2_metadata: [0; MAX_ITERM2_METADATA_BYTES],
            iterm2_metadata_len: 0,
            escape_bytes_in_flight: 0,
            discarding_oversized_escape: false,
            discard_escape_pending_esc: false,
            discard_exits_on_newline: false,
            escape_family: EscapeFamily::Ground,
            cell_px: None,
        }
    }

    /// Tell the parser the pane's cell size in pixels, which sizes a kitty placement that gives no
    /// `c` or `r`, and every Sixel and iTerm2 image, and so decides how far each moves the cursor.
    /// Non-positive sizes are ignored.
    pub fn set_cell_pixel_size(&mut self, cell_width_px: f32, cell_height_px: f32) {
        if cell_width_px.is_finite()
            && cell_height_px.is_finite()
            && cell_width_px > 0.0
            && cell_height_px > 0.0
        {
            self.cell_px = Some((cell_width_px, cell_height_px));
            self.performer.report_cell_px = Some((cell_width_px, cell_height_px));
        }
    }

    /// Tell the parser the theme default foreground colour. Used to answer
    /// `OSC 10 ; ? ST` queries from the shell/TUI. nvim sends OSC 10/11
    /// at startup to learn the terminal's defaults so it can render cells
    /// declared with `fg=NONE`/`bg=NONE` consistently.
    pub fn set_theme_fg(&mut self, red: u8, green: u8, blue: u8) {
        self.performer.theme_fg = Some((red, green, blue));
    }

    /// Tell the parser the theme default background colour. Used to answer
    /// `OSC 11 ; ? ST` queries (see [`Parser::set_theme_fg`]).
    pub fn set_theme_bg(&mut self, red: u8, green: u8, blue: u8) {
        self.performer.theme_bg = Some((red, green, blue));
    }

    /// Tell the parser the theme cursor colour. Used to answer
    /// `OSC 12 ; ? ST` queries. When unset, OSC 12 falls back to the
    /// theme foreground.
    pub fn set_theme_cursor(&mut self, red: u8, green: u8, blue: u8) {
        self.performer.theme_cursor = Some((red, green, blue));
    }

    /// Seed one slot (0..=15) of the 16-colour ANSI palette used to answer
    /// `OSC 4 ; <index> ; ? ST` queries. Indices map to the standard xterm
    /// layout: 0..=7 normal, 8..=15 bright. Some CLIs (e.g. GitHub Copilot)
    /// require the full palette query reply to enable their richer prompt
    /// frame — without it they treat the terminal as colourless.
    pub fn set_theme_palette_color(&mut self, index: u8, red: u8, green: u8, blue: u8) {
        if (index as usize) < self.performer.theme_palette.len() {
            self.performer.theme_palette[index as usize] = Some((red, green, blue));
        }
    }

    /// Whether DECSET ?1004 (focus reporting) is currently enabled. App should
    /// send `\e[I` / `\e[O` on focus in/out when this is true.
    pub fn focus_reporting_enabled(&self) -> bool {
        self.performer.focus_reporting
    }

    /// Give the pane's shell `token`: OSC 133 markers carrying `sonicterm_token=<token>` are then
    /// authenticated, a wrong token is dropped, and once one authenticated marker arrived every
    /// tokenless marker is dropped too, so command output cannot forge or downgrade them.
    pub fn set_shell_token(&mut self, token: Option<String>) {
        self.performer.shell_token = token.filter(|token| !token.is_empty());
    }

    /// Give the parser the pane's input flag, set once anyone types into the pane. A token first
    /// seen after that is no longer the shell's own secret: whatever ran the input could have read
    /// it, so its markers are admitted unauthenticated and never latch the pane.
    pub fn set_shell_input_seen(&mut self, input_seen: Option<Arc<AtomicBool>>) {
        self.performer.shell_input_seen = input_seen;
    }

    /// Whether an OSC 133 marker carrying the pane's shell token has arrived.
    pub fn shell_markers_authenticated(&self) -> bool {
        self.performer.shell_authenticated
    }

    /// What the newest OSC 133 marker, admitted or dropped, said about the running shell.
    pub fn shell_integration_state(&self) -> ShellIntegrationState {
        self.performer.shell_state
    }

    /// Borrow the underlying [`Grid`] — used by the renderer to read cells.
    pub fn grid(&self) -> &Grid {
        &self.performer.grid
    }

    /// Mutably borrow the grid for cell and history operations; use [`Self::resize`] for geometry.
    pub fn grid_mut(&mut self) -> &mut Grid {
        &mut self.performer.grid
    }

    /// Resize the grid and reset scrolling margins only when bounded cell dimensions change.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let before = (self.performer.grid.cols, self.performer.grid.rows);
        self.performer.grid.resize(cols, rows);
        if before != (self.performer.grid.cols, self.performer.grid.rows) {
            // Absolute margins must not survive a change to the bounded screen dimensions.
            self.performer.scroll_top = None;
            self.performer.scroll_bottom = None;
        }
    }

    /// Resize for the terminal's own geometry (a window or pane size change). When the rows
    /// shrink under a live prompt on the primary screen (the semantic mode is a prompt or input
    /// with an anchor, and `redraw` is not `0`) and the cursor would fall off the new height, the
    /// rows above it first scroll into history, so the cursor's row keeps its cells and column on
    /// the new bottom row. Nothing is blanked; rows below the cursor are cut as [`Self::resize`]
    /// cuts them. Every other resize is exactly [`Self::resize`].
    pub fn resize_terminal(&mut self, cols: u16, rows: u16) -> ResizeOutcome {
        let (_, bounded_rows) = sonicterm_grid::grid::bounded_grid_size(cols.into(), rows.into());
        let grid = &mut self.performer.grid;
        let semantic = grid.semantic();
        let live_prompt = !grid.is_alt()
            && semantic.anchor.is_some()
            && !matches!(semantic.mode, SemanticMode::Output)
            && semantic.options.redraw != PromptRedraw::Off;
        let scrolled_rows = if live_prompt && bounded_rows < grid.rows {
            // A live prompt losing rows scrolls just enough that its cursor row is the last.
            (grid.cursor.row + 1).saturating_sub(bounded_rows)
        } else {
            // When: no `live_prompt` loses rows, the resize clips exactly as `resize` does.
            0
        };
        if scrolled_rows > 0 {
            // The scroll path keeps the rows in history (or recycles them with scrollback off),
            // and the cursor follows its row up.
            grid.scroll_up(scrolled_rows);
            grid.cursor.row -= scrolled_rows;
        }
        self.resize(cols, rows);
        ResizeOutcome { scrolled_rows }
    }

    /// Borrow the hyperlink registry (OSC 8 interned uris).
    pub fn hyperlinks(&self) -> &HyperlinkRegistry {
        &self.performer.hyperlinks
    }

    /// Currently-active hyperlink id, if any.
    pub fn current_hyperlink(&self) -> Option<HyperlinkId> {
        self.performer.current_hyperlink
    }

    /// Latest OSC 0/2 window title (sticky), or `None` if no title has been
    /// set. Used by the tab bar to label tabs with the shell's reported title.
    pub fn title(&self) -> Option<&str> {
        self.performer.title.as_deref()
    }

    /// Latest OSC 1 icon title (sticky), the tab name a program asked for, or `None` while none is
    /// set. Program-supplied display text: never logged or evaluated.
    pub fn icon_title(&self) -> Option<&str> {
        self.performer.icon_title.as_deref()
    }

    /// The pane's OSC 1337 `SetUserVar` variables as a shared snapshot, cheap to take under the
    /// parser lock and read after it. Program-supplied display metadata: never logged or evaluated.
    pub fn user_vars(&self) -> Arc<UserVars> {
        Arc::clone(&self.performer.user_vars)
    }

    /// Latest displayed working-directory path from OSC 7, OSC 9;9 or OSC 1337 `CurrentDir`, or
    /// `None` if none was reported or an empty report cleared it. Kept for tab titles;
    /// security-sensitive consumers must use [`Self::osc7_cwd`] so authority provenance is retained.
    pub fn cwd(&self) -> Option<&str> {
        self.performer.cwd.as_deref()
    }

    /// Latest host-aware working-directory snapshot, from any source; `None` when the latest report
    /// was empty, malformed, cut or a bare `CurrentDir`. The app still checks its host and path.
    pub fn osc7_cwd(&self) -> Option<&Osc7Cwd> {
        self.performer.osc7_cwd.as_ref()
    }

    /// Monotonic identity of the latest working-directory report, revocations included.
    pub fn cwd_revision(&self) -> u64 {
        self.performer.cwd_revision
    }
}

/// What [`Parser::resize_terminal`] did beyond a plain resize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResizeOutcome {
    /// Rows scrolled into history to keep a live prompt's cursor row visible; 0 when the resize
    /// only clipped, as [`Parser::resize`] does.
    pub scrolled_rows: u16,
}

/// Constant-size classification of the only supported DECRQSS selector.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DecrqssRequest {
    Empty,
    Sgr,
    Unsupported,
}

struct Performer {
    grid: Grid,
    /// The pane's shell token: OSC 133 markers carrying it are the shell's own. Kept across RIS,
    /// because output controls RIS.
    shell_token: Option<String>,
    /// A marker carried `shell_token`, so tokenless markers are dropped for the parser's life.
    shell_authenticated: bool,
    /// What the newest shell marker said, including one dropped after the latch.
    shell_state: ShellIntegrationState,
    /// Set once the pane took input; a token first seen after it never latches the pane.
    shell_input_seen: Option<Arc<AtomicBool>>,
    /// The command markers this parse section admitted, until the host takes them.
    section_commands: vt_semantic::SectionCommands,
    fg: Color,
    bg: Color,
    flags: CellFlags,
    underline_style: UnderlineStyle,
    underline_color: Option<Color>,
    events: Vec<VtEvent>,
    hyperlinks: HyperlinkRegistry,
    current_hyperlink: Option<HyperlinkId>,
    /// Scrollback-eviction count at the last reclaim sweep.
    ///
    /// The backoff below is only valid while the grid still looks the way it
    /// did when the sweep found nothing. Evicting a row turns live links into
    /// garbage, so a change here releases the backoff immediately rather than
    /// making the next 256 links wait out a counter set against a grid that no
    /// longer exists.
    hyperlink_reclaim_scanned_at: u64,
    /// Rejected OSC 8 links since the last reclaim sweep.
    ///
    /// Bounds how often a full-grid scan may run. When every interned link is
    /// genuinely still on screen a sweep frees nothing, and without this an
    /// output stream of distinct links would scan the whole grid once per
    /// link — turning a dead feature into a stall.
    hyperlink_reclaim_backoff: u32,
    /// What DECSC, ?1048 and ?1049 saved on the main and alternate screens.
    saved_cursors: [Option<vt_modes::SavedCursor>; 2],
    bracketed_paste: bool,
    /// DECSET 5522: the program asked for paste events instead of pasted text.
    paste_events: bool,
    /// Set-to-reset transitions of `paste_events`, by DECRST or RIS; wraps.
    paste_events_resets: u64,
    /// DECSET 1005/1006/1015/1016 mouse report encoding.
    mouse_format: MouseFormat,
    /// DECCKM ?1 — application cursor keys. When set, the arrow keys (and the
    /// synthetic arrow sequences SonicTerm emits for alt-screen wheel scroll)
    /// must use the `ESC O A` form instead of `ESC [ A`.
    app_cursor_keys: bool,
    /// DECKPAM/DECKPNM application-keypad selection.
    app_keypad: bool,
    /// DECBKM ?67 — Backspace selects BS while set and DEL while reset.
    backarrow_key: bool,
    /// ANSI mode 20 — Return sends CR LF while set.
    newline_mode: bool,
    /// xterm `modifyOtherKeys` level selected by `CSI > 4 ; Ps m`.
    modify_other_keys: u8,
    /// DEC9001 is pane-global even though Kitty flags belong to each screen.
    win32_input: bool,
    /// Saturates at the packed 48-bit sentinel; RIS never reuses an old generation.
    keyboard_protocol_epoch: u64,
    /// DECSET ?1000/?1002/?1003 mouse tracking selected by the application.
    mouse_tracking: MouseTracking,
    focus_reporting: bool,
    /// DEC 2026: an application update is open and should be presented only once it ends.
    synchronized_output: bool,
    /// Reset-to-set transitions of `synchronized_output`; see [`SyncState::epoch`].
    sync_epoch: u64,
    /// Set-to-reset transitions of `synchronized_output`; see [`SyncState::resets`].
    sync_resets: u64,
    /// Latest OSC 0/2 title (sticky — survives consumed events).
    title: Option<String>,
    /// Latest OSC 1 icon title, the tab name a program asked for; OSC 0, an empty or bare OSC 1
    /// and RIS clear it, and OSC 2 leaves it.
    icon_title: Option<String>,
    /// OSC 1337 `SetUserVar` variables, shared with readers as a snapshot; RIS keeps them.
    user_vars: Arc<UserVars>,
    /// OSC 7501 records, shared with readers as a snapshot; RIS removes them.
    program_status: Arc<ProgramStatus>,
    /// Set when the current advance changed `program_status`, so it publishes one summary.
    program_status_dirty: bool,
    /// Whether `program_status` holds a `done` or `error` record, stored at each change under the
    /// parser lock, so the host's key and focus paths read the parser's state without locking.
    program_status_unseen: Arc<std::sync::atomic::AtomicBool>,
    /// Discarded OSC 7501 reports, counted so their log line is rate-limited.
    program_status_refusals: u64,
    /// Latest permissively read directory path, from any source, used only for tab titles.
    cwd: Option<String>,
    /// Latest strictly parsed host-aware snapshot used for path resolution.
    osc7_cwd: Option<Osc7Cwd>,
    /// Monotonic identity of directory reports, including same-value ABA changes.
    cwd_revision: u64,
    reply_tx: Option<Sender<Vec<u8>>>,
    captured_replies: std::cell::RefCell<Option<Vec<u8>>>,
    reply_queue_full_warned: std::sync::atomic::AtomicBool,
    /// The colors the program set for this pane (OSC 4/10/11/12/21), over the theme defaults.
    color_overrides: sonicterm_types::ColorOverrides,
    /// Theme default foreground (sRGB), answering OSC 10 `?` while the program set none.
    /// `None` means the parser was never told a theme — query replies are
    /// suppressed in that case so we don't lie to the shell.
    theme_fg: Option<(u8, u8, u8)>,
    /// Theme default background (sRGB), used to answer OSC 11 `?` queries.
    /// nvim queries this to colour cells painted with `bg=NONE` (e.g.
    /// neo-tree icon cells); without a reply nvim guesses (27,29,30)
    /// instead of SonicTerm's actual theme bg.
    theme_bg: Option<(u8, u8, u8)>,
    /// Theme cursor colour (sRGB), used to answer OSC 12 `?` queries.
    /// Falls back to `theme_fg` if unset.
    theme_cursor: Option<(u8, u8, u8)>,
    /// Theme selection background, selection foreground and cursor text (sRGB), answering OSC 17,
    /// OSC 19 and the OSC 21 `cursor_text` key while the program set none.
    theme_selection_bg: Option<(u8, u8, u8)>,
    theme_selection_fg: Option<(u8, u8, u8)>,
    theme_cursor_text: Option<(u8, u8, u8)>,
    /// 16-colour ANSI palette (sRGB) used to answer `OSC 4 ; <i> ; ? ST`
    /// queries (index 0..=15: 0-7 normal, 8-15 bright). Per-slot `None`
    /// suppresses that slot's reply so we never report a colour we were
    /// not told.
    theme_palette: [Option<(u8, u8, u8)>; 16],
    /// Whether the seeded theme is dark or light, answering DSR 996; `None` until a theme is seeded.
    theme_color_scheme: Option<sonicterm_types::ColorScheme>,
    /// The query-visible theme colors and scheme at the last finished theme update, which a later
    /// update compares against; `None` before the first, which is the pane's creation seed.
    reported_theme: Option<ThemeFingerprint>,
    /// DEC mode 2031: the program asked to be told when the color scheme or palette changes.
    color_scheme_updates: bool,
    /// The cursor shape and steadiness the program asked for with DECSCUSR; `None` draws the
    /// configured cursor.
    cursor_request: Option<sonicterm_types::CursorRequest>,
    /// Last DEC 25 visibility sent to the host; frame capture cannot wait for event delivery.
    cursor_visible: bool,
    /// OSC 99 notifications still receiving chunks, bounded.
    kitty_notifications: kitty_notify::KittyNotifications,
    /// The cell size in pixels the host last reported, answering `CSI 16 t`; mirrors the parser's.
    report_cell_px: Option<(f32, f32)>,
    /// DECSTBM scrolling region top margin (visible-row, 0-based,
    /// inclusive). `None` means "no region set — full screen".
    scroll_top: Option<u16>,
    /// DECSTBM scrolling region bottom margin (visible-row, 0-based,
    /// inclusive).
    scroll_bottom: Option<u16>,
    /// Whether direct ASCII printing may bypass vte.
    ///
    /// [`Parser::escape_family`] owns sequence boundaries. This flag only stays
    /// false while vte must retain byte-level ownership, including partial UTF-8
    /// and DCS passthrough.
    fast_path_ready: bool,
    /// Most-recently-printed graphic character, for CSI `b` (REP).
    /// ECMA-48: REP repeats the GRAPHIC CHARACTER immediately preceding
    /// REP in the data stream. Reset when a control function intervenes.
    last_printed_char: Option<char>,
    /// Printed text for stream readers; `None` unless one has armed it.
    tap: Option<Box<vt_tap::OutputTap>>,
    dcs_capture: Option<MediaCapture>,
    /// Pool this parser's media captures stage in.
    staging_pool: Arc<CaptureStagingPool>,
    /// A chunked kitty transfer spanning APCs, holding the parser's one staging reservation.
    ///
    /// Owned here rather than by the parser so the Sixel hook can end it before reserving.
    kitty_transfer: Option<vt_kitty_stream::KittyTransfer>,
    /// Query selectors never retain terminal-controlled payload bytes.
    decrqss: Option<DecrqssRequest>,
    /// vte unhooks at ESC, before the following byte proves an ST terminator.
    decrqss_awaiting_backslash: bool,
    /// Kitty keyboard flag stacks for the main and alternate screens.
    ///
    /// Each screen owns independent progressive-enhancement state, as required
    /// by the protocol. Empty stack means flags 0 and legacy encoding.
    kitty_kbd_flags: [Vec<u8>; 2],
    /// OSC 22 pointer-shape stacks for the main and alternate screens, and the published shape.
    pointer_shape: vt_pointer_shape::PointerShapeState,
    /// Set when a Sixel or iTerm2 image is queued, ending the advance prefix after it so the host
    /// moves the cursor past the image before the text after it is parsed.
    image_yield: bool,
}

/// Maximum depth of the kitty keyboard flag stack. The protocol allows nested
/// push/pop but a misbehaving app must not be able to grow it without bound.
const KITTY_KBD_STACK_MAX: usize = 32;

fn split_once_byte(bytes: &[u8], needle: u8) -> Option<(&[u8], &[u8])> {
    let pos = bytes.iter().position(|byte| *byte == needle)?;
    Some((&bytes[..pos], &bytes[pos + 1..]))
}

#[cfg(test)]
#[path = "vt_tests.rs"]
mod vt_tests;

#[cfg(test)]
#[path = "vt_resize_tests.rs"]
mod vt_resize_tests;

#[path = "vt_display.rs"]
mod vt_display;

#[path = "vt_modes.rs"]
mod vt_modes;

#[path = "vt_stream.rs"]
mod vt_stream;

#[path = "vt_capture.rs"]
mod vt_capture;

#[path = "vt_body.rs"]
mod vt_body;

#[path = "vt_dispatch.rs"]
mod vt_dispatch;

#[path = "vt_edits.rs"]
mod vt_edits;

#[path = "vt_osc.rs"]
mod vt_osc;

#[path = "vt_semantic.rs"]
mod vt_semantic;

#[path = "vt_performer.rs"]
mod vt_performer;

#[path = "vt_raw_osc.rs"]
mod vt_raw_osc;

#[path = "vt_clipboard.rs"]
mod vt_clipboard;

#[path = "vt_color.rs"]
mod vt_color;

#[path = "vt_color_spec.rs"]
mod vt_color_spec;

#[path = "vt_x11_colors.rs"]
mod vt_x11_colors;

#[path = "vt_kitty.rs"]
mod vt_kitty;

#[path = "vt_kitty_clipboard.rs"]
mod vt_kitty_clipboard;

#[path = "vt_kitty_stream.rs"]
mod vt_kitty_stream;

#[path = "vt_kitty_cursor.rs"]
mod vt_kitty_cursor;

#[path = "vt_image_cursor.rs"]
mod vt_image_cursor;

#[path = "vt_tap.rs"]
mod vt_tap;

#[path = "vt_host_reports.rs"]
mod vt_host_reports;

#[path = "vt_pointer_shape.rs"]
mod vt_pointer_shape;

#[path = "vt_user_vars.rs"]
mod vt_user_vars;

#[path = "vt_program_status.rs"]
mod vt_program_status;
pub use vt_display::TerminalFacts;
use vt_host_reports::ThemeFingerprint;
pub use vt_kitty::{KittyAction, KittyCommand, KittyCommandError, KittyDelete, KittyMedium};
pub use vt_kitty_clipboard::{
    kitty_clipboard_operation, kitty_clipboard_status_reply, parse_kitty_clipboard_metadata,
    KittyClipboardLocation, KittyClipboardMetadata, KittyClipboardMetadataError,
    KittyClipboardOperation, KittyClipboardRequest, KittyClipboardStatus,
    MAX_KITTY_CLIPBOARD_ID_BYTES, MAX_KITTY_CLIPBOARD_METADATA_BYTES,
    MAX_KITTY_CLIPBOARD_MIME_BYTES, MAX_KITTY_CLIPBOARD_PACKET_BYTES,
    MAX_KITTY_CLIPBOARD_PASSWORD_BYTES,
};
pub use vt_pointer_shape::{pointer_shape_of_snapshot, PointerShape};
pub use vt_program_status::{
    ProgramStatus, StatusKind, StatusRecord, StatusState, StatusSummary, StatusTop,
};
pub use vt_semantic::SectionCommands;
pub use vt_tap::{ByteRedactor, TapAppend, TapHold, TapText, OUTPUT_TAP_CHARS};
pub use vt_user_vars::UserVars;

use vt_capture::parse_iterm2_file_event;
pub use vt_osc::{parse_osc7_cwd, parse_osc7_cwd_snapshot};

#[cfg(test)]
#[path = "vt_test_support.rs"]
mod vt_test_support;

#[cfg(test)]
#[path = "vt_fuzz_tests.rs"]
mod vt_fuzz_tests;
