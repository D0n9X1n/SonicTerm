pub(super) use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
pub(super) use sonicterm_grid::grid::Grid;
pub(super) use sonicterm_ui::pane::Rect;
pub(super) use sonicterm_vt::vt::{CaptureStagingPool, MediaProtocol};

use super::*;

pub(super) fn app_with_unavailable_shell() -> App {
    // A child path below the test executable cannot launch a shell or read user shell profiles.
    let shell = std::env::current_exe().expect("test executable").join("unavailable-shell");
    let config = Config {
        terminal: sonicterm_cfg::config::TerminalConfig {
            shell: Some(shell.to_string_lossy().into_owned()),
            ..Default::default()
        },
        ..Config::default()
    };
    App::new(Theme::default(), config, Keymap::default())
}

/// Count only parser work on warm flat rows, not input construction or inspection.
/// A linked wide graphic retains two boxes; an unlinked ordinary cell needs none.
#[test]
fn printable_stream_consumes_every_byte_and_allocates_only_retained_cells() {
    use crate::lib_tests::CountAllocations;
    use sonicterm_types::FatAttributes;

    let mut measurements = Vec::new();
    for (name, unit, cells, linked) in [
        ("ascii", "abcd", 4, false),
        ("controls", "a\tb\x1b[31mc\x1b[0m", 3, false),
        ("unicode", "é界λ", 4, false),
        ("compile", "\x1b[32mCompiling\x1b[0m lib v1.0\r\n", 18, false),
        ("linked ascii", "abcd", 4, true),
        ("linked unicode", "é界λ", 4, true),
    ] {
        for repeats in [1, 16] {
            let bytes = unit.repeat(repeats);
            let mut parser =
                Parser::new_with_staging_pool(Grid::new(256, 20), None, CaptureStagingPool::new());
            parser.advance(b"warm\r\x1b[32m\x1b[0m");
            if linked {
                parser.advance(b"\x1b]8;;https://example.com/\x07");
            }
            parser.advance(b">");
            let counter = CountAllocations::start();
            let (taken, events, replies) = parser.advance_with_replies(bytes.as_bytes());
            let allocations = counter.count();
            drop(counter);
            assert_eq!(taken, bytes.len(), "{name}");
            assert!(events.is_empty() && replies.is_empty());
            let grid = parser.grid();
            let written = (0..grid.rows)
                .map(|row| {
                    let line = grid.row(row);
                    assert!(line.storage().is_flat());
                    line.fat_attribute_bytes() / std::mem::size_of::<FatAttributes>()
                })
                .sum::<usize>();
            let expected = cells * repeats;
            let retained = if linked { expected } else { 0 };
            assert_eq!(written, retained + usize::from(linked), "{name}: includes the prefix");
            assert_eq!(grid.lines_scrolled(), 0);
            if name == "compile" {
                assert_eq!((usize::from(grid.cursor.row), grid.cursor.col), (repeats, 0));
            } else if name == "controls" {
                assert_eq!(usize::from(grid.cursor.col), repeats * 8 + 2);
            } else {
                assert_eq!(usize::from(grid.cursor.col), expected + 1);
            }
            measurements.push((name, taken, expected, allocations, retained as u64));
        }
    }
    eprintln!("stream, bytes, cells, allocations, retained: {measurements:?}");
    assert!(
        measurements.iter().all(|(_, _, _, calls, retained)| calls == retained),
        "{measurements:?}"
    );
}

/// On a warm, unpinned flat row, a printable ASCII run needs only the rare boxes its
/// cells retain. Prime the parser and establish the prefix's retained cost before counting.
#[test]
fn printable_ascii_allocates_only_the_retained_linked_cell_boxes() {
    use sonicterm_types::{CellFlags, Color, FatAttributes, UnderlineStyle};

    let run = b"Abc 0123 xyz!?~";
    for linked in [false, true] {
        let mut parser =
            Parser::new_with_staging_pool(Grid::new(40, 2), None, CaptureStagingPool::new());
        parser.advance(b"warm flat storage\r");
        if linked {
            parser
                .advance(b"\x1b[1;31;44m\x1b[4:3;58;2;0;255;255m\x1b]8;;https://example.com/\x07");
        }
        parser.advance(b">");
        let link = parser.current_hyperlink();
        assert_eq!(link.is_some(), linked);
        if let Some(id) = link {
            assert_eq!(
                parser.hyperlinks().lookup(id).unwrap().uri.as_ref(),
                "https://example.com/"
            );
        }
        parser.grid_mut().clear_dirty();
        let grid = parser.grid();
        assert!(grid.row(0).storage().is_flat());
        let retained = grid.row(0).fat_attribute_bytes();
        let box_bytes = std::mem::size_of::<FatAttributes>();
        assert_eq!(retained, if linked { box_bytes } else { 0 });
        let content = grid.content_seq();
        let dirty = grid.dirty_generation();
        let revision = grid.revision();
        let counter = crate::lib_tests::CountAllocations::start();
        let events = parser.advance(run);
        let allocations = counter.count();
        drop(counter);

        assert!(events.is_empty());
        let grid = parser.grid();
        let line = grid.row(0);
        assert!(line.storage().is_flat());
        assert_eq!(grid.cursor.row, 0);
        assert_eq!(usize::from(grid.cursor.col), run.len() + 1);
        assert!(!grid.pending_wrap());
        assert_eq!(grid.revision(), revision + run.len() as u64);
        assert_eq!(grid.dirty_generation(), dirty + run.len() as u64);
        assert!(grid.dirty_rows().eq([0]));
        assert_eq!(grid.row_content_seq_at_abs(0), Some(content + run.len() as u64));
        assert_eq!(line[0].ch, '>');
        for (offset, &byte) in run.iter().enumerate() {
            let cell = &line[offset + 1];
            assert_eq!(cell.ch, char::from(byte));
            assert_eq!(cell.hyperlink(), link);
            assert_eq!(cell.has_fat(), linked);
            if linked {
                assert_eq!(cell.flags, CellFlags::BOLD | CellFlags::UNDERLINE);
                assert_eq!((cell.fg, cell.bg), (Color::Indexed(1), Color::Indexed(4)));
                assert_eq!(cell.underline_style(), UnderlineStyle::Curly);
                assert_eq!(cell.underline_color(), Some(Color::Rgb(0, 255, 255)));
            } else {
                assert!(cell.flags.is_empty());
                assert_eq!(cell.underline_style(), UnderlineStyle::Single);
                assert_eq!(cell.underline_color(), None);
            }
        }
        let boxes = if linked { run.len() } else { 0 };
        assert_eq!(line.fat_attribute_bytes(), retained + boxes * box_bytes);
        assert_eq!(allocations, boxes as u64, "linked={linked}: only final cells need boxes");
    }
}

/// A pane and its worker handles that stage captures and trim media in private
/// pools, so a batch that opens a capture is admitted whatever sibling tests hold.
pub(super) fn pane_and_worker_handles() -> (PaneState, PaneVtHandles) {
    let parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, CaptureStagingPool::new());
    let pane = PaneState::new_with_media_pool(
        Arc::new(Mutex::new(parser)),
        None,
        &crate::app::media::InlineMediaPool::new(),
    );
    let worker = PaneVtHandles::from_pane_state(&pane);
    (pane, worker)
}

/// A pane worker whose pane counts into `stats`.
pub(super) fn counting_worker_handles(
    stats: &Arc<crate::app::frame_counters::VtFrameStats>,
) -> (PaneState, PaneVtHandles) {
    let parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, CaptureStagingPool::new());
    let mut pane = PaneState::new_with_media_pool(
        Arc::new(Mutex::new(parser)),
        None,
        &crate::app::media::InlineMediaPool::new(),
    );
    pane.frame_counters =
        Some(crate::app::frame_counters::PaneFrameCounters::new(Arc::clone(stats)));
    let worker = PaneVtHandles::from_pane_state(&pane);
    (pane, worker)
}

/// The pane's published synchronized-output word, decoded deadline and reset count.
pub(super) fn published_sync(handles: &PaneVtHandles) -> (u64, Option<Instant>, u64) {
    (
        handles.sync_word.load(Ordering::Acquire),
        read_published_sync(&handles.sync_word, &handles.sync_deadline_word).deadline,
        handles.sync_resets.load(Ordering::Relaxed),
    )
}

/// Run one batch as the VT worker does: note it, parse and publish it through the production
/// publisher with the worker's latch, then take the flush decision. One instant, `at`, is both the
/// native read stamp and the clock for publication and the decision. Each send records the
/// output generation it observed, so a test can tell whether the batch was published first.
pub(super) fn worker_step(
    handles: &PaneVtHandles,
    flush: &mut OutputFlush,
    bytes: &[u8],
    at: Instant,
    sends: &mut Vec<u64>,
) {
    flush.receive(bytes.len(), at);
    publish_pane_vt_batch_with(
        handles,
        bytes,
        Some(at),
        &mut None,
        &mut flush.sync_latch,
        |_| Err(crate::app::media::KittyError::Invalid),
        |_| {},
        || at,
        |_| {},
    );
    flush
        .after_batch(handles, at, || sends.push(handles.output_generation.load(Ordering::Acquire)));
}

/// The instant the pane's published synchronized-output deadline names.
pub(super) fn published_deadline(handles: &PaneVtHandles) -> Instant {
    read_published_sync(&handles.sync_word, &handles.sync_deadline_word)
        .deadline
        .expect("the deadline belongs to the published epoch")
}

/// One captured tracing event: its target, message and integer fields.
#[derive(Clone, Debug, Default)]
pub(super) struct SyncLogEvent {
    pub(super) target: String,
    pub(super) message: String,
    pub(super) fields: Vec<(String, u64)>,
}

impl tracing::field::Visit for SyncLogEvent {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.fields.push((field.name().to_owned(), value));
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }
}

/// A layer that keeps every event it sees.
#[derive(Clone, Default)]
pub(super) struct SyncLogCapture(Arc<Mutex<Vec<SyncLogEvent>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for SyncLogCapture {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let mut captured =
            SyncLogEvent { target: event.metadata().target().to_owned(), ..Default::default() };
        event.record(&mut captured);
        self.0.lock().push(captured);
    }
}

/// Run `body` under a capturing subscriber and return what it logged.
pub(super) fn capture_sync_log(body: impl FnOnce()) -> Vec<SyncLogEvent> {
    use tracing_subscriber::layer::SubscriberExt;
    let capture = SyncLogCapture::default();
    let subscriber = tracing_subscriber::Registry::default().with(capture.clone());
    sonicterm_logging::test_capture::with_default(subscriber, body);
    let events = capture.0.lock().clone();
    events
}

/// The parser sections a counting worker has timed so far.
pub(super) fn sections_parsed(stats: &crate::app::frame_counters::VtFrameStats) -> u64 {
    stats.parse.snapshot().count()
}

/// The text of the `fn name` item in `source`, through its closing brace at the same indent.
pub(super) fn item_body<'source>(source: &'source str, signature: &str) -> &'source str {
    let start = source.find(signature).unwrap_or_else(|| panic!("{signature} not found"));
    let line_start = source[..start].rfind('\n').map_or(0, |index| index + 1);
    let indent = &source[line_start..start];
    let closing = format!("\n{indent}}}\n");
    let end = source[start..].find(&closing).expect("item end") + start;
    &source[start..end]
}

/// The deadline publication stores for a batch parsed at `at`: the bound, at microsecond precision.
pub(super) fn stored_deadline(at: Instant) -> Instant {
    crate::app::sync_clock::instant_at_micros(crate::app::sync_clock::micros_at(
        at + SYNC_OUTPUT_TIMEOUT,
    ))
}

/// A test timeline's start: a whole number of microseconds after the deadline origin, so a
/// published deadline is exactly its batch's instant plus the bound.
pub(super) fn test_base() -> Instant {
    crate::app::sync_clock::origin() + Duration::from_secs(5)
}

/// A counting worker over a `cols` x `rows` grid keeping `scrollback` history rows, targeted at
/// window 7, with its pane's echo watch.
pub(super) fn echo_worker(
    cols: u16,
    rows: u16,
    scrollback: usize,
) -> (PaneState, PaneVtHandles, Arc<crate::app::echo_watch::EchoWatch>) {
    let stats = Arc::new(crate::app::frame_counters::VtFrameStats::default());
    let mut grid = Grid::new(cols, rows);
    grid.set_scrollback_limit(scrollback);
    let parser = Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new());
    let mut pane = PaneState::new_with_media_pool(
        Arc::new(Mutex::new(parser)),
        None,
        &crate::app::media::InlineMediaPool::new(),
    );
    pane.frame_counters = Some(crate::app::frame_counters::PaneFrameCounters::new(stats));
    *pane.redraw_target.lock() = Some(echo_window());
    let handles = PaneVtHandles::from_pane_state(&pane);
    let watch = Arc::clone(&handles.frame_counters.as_ref().expect("counting").echo);
    (pane, handles, watch)
}

/// The window every echo worker targets.
pub(super) fn echo_window() -> WindowId {
    WindowId::from(7)
}

/// Arm `watch` with `token` for `character` at (`abs_row`, `col`) under the grid's identity now.
pub(super) fn arm_echo(
    watch: &crate::app::echo_watch::EchoWatch,
    handles: &PaneVtHandles,
    token: u64,
    (abs_row, col, character): (u64, u16, char),
    armed_at: Instant,
) {
    let identity = crate::app::echo_watch::EchoRowIdentity::of(handles.parser.lock().grid());
    let target = crate::app::echo_watch::EchoWatchTarget { abs_row, col, character, identity };
    watch.arm(crate::app::echo_watch::ArmToken::for_test(token), target, armed_at);
}

/// Parse and publish one batch with every clock read at `at`.
pub(super) fn echo_batch(handles: &PaneVtHandles, bytes: &[u8], at: Instant) {
    publish_pane_vt_batch_with(
        handles,
        bytes,
        None,
        &mut None,
        &mut SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |_| {},
        || at,
        |_| {},
    );
}

/// Flush the worker's output with every new clock read at `at`, delivering through `accept`;
/// returns the windows it sent to.
pub(super) fn echo_flush(handles: &PaneVtHandles, at: Instant, accept: bool) -> Vec<WindowId> {
    let mut sent = Vec::new();
    send_output_redraw(
        &handles.redraw_target,
        &handles.output_outstanding,
        handles.frame_counters.as_ref(),
        || at,
        |window| {
            sent.push(window);
            accept
        },
    );
    sent
}

/// The watch's record, which every armed test has.
pub(super) fn echo_trace(
    watch: &crate::app::echo_watch::EchoWatch,
) -> crate::app::echo_watch::EchoTrace {
    watch.peek().expect("an armed record")
}

/// One worker step through the production flush decision, delivering through `send_output_redraw`
/// with every clock read at `at`.
pub(super) fn echo_worker_step(
    handles: &PaneVtHandles,
    flush: &mut OutputFlush,
    bytes: &[u8],
    at: Instant,
    sends: &mut Vec<WindowId>,
) {
    flush.receive(bytes.len(), at);
    publish_pane_vt_batch_with(
        handles,
        bytes,
        None,
        &mut None,
        &mut flush.sync_latch,
        |_| Err(crate::app::media::KittyError::Invalid),
        |_| {},
        || at,
        |_| {},
    );
    flush.after_batch(handles, at, || sends.extend(echo_flush(handles, at, true)));
}

/// Arm `watch` as a timeline owner would, with token `token`, for `X` at row 0, column 2.
pub(super) fn arm_echo_timeline(
    watch: &crate::app::echo_watch::EchoWatch,
    handles: &PaneVtHandles,
    token: u64,
    armed_at: Instant,
) {
    let identity = crate::app::echo_watch::EchoRowIdentity::of(handles.parser.lock().grid());
    let target =
        crate::app::echo_watch::EchoWatchTarget { abs_row: 0, col: 2, character: 'X', identity };
    let timeline = crate::app::echo_timeline::SlotTimeline::new(
        true,
        crate::app::echo_timeline::InitialPermit::Absent,
    );
    watch.arm_with(
        crate::app::echo_watch::ArmToken::for_test(token),
        target,
        armed_at,
        Some(timeline),
    );
}

/// Parse and publish one batch whose chunk was read at `read_at`, every parse clock read at `at`.
pub(super) fn echo_batch_read(
    handles: &PaneVtHandles,
    bytes: &[u8],
    read_at: Option<Instant>,
    at: Instant,
) {
    publish_pane_vt_batch_with(
        handles,
        bytes,
        read_at,
        &mut None,
        &mut SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |_| {},
        || at,
        |_| {},
    );
}

/// Freeze and transfer token `token`'s timeline from `watch` as the owner's take would.
pub(super) fn echo_timeline_of(
    watch: &crate::app::echo_watch::EchoWatch,
    token: u64,
) -> crate::app::EchoTimelineV1 {
    let token = crate::app::echo_watch::ArmToken::for_test(token);
    watch.take_with(token, Some(crate::app::echo_timeline::FrozenFlood::empty()));
    match watch.transfer_timeline(token) {
        crate::app::EchoTimelineTakeV1::Timeline(timeline) => timeline,
        other => panic!("timeline transfer returned {other:?}"),
    }
}

/// The recorded `LatestChunkRead` times, in record order.
pub(super) fn chunk_reads(timeline: &crate::app::EchoTimelineV1) -> Vec<u64> {
    timeline
        .events
        .iter()
        .filter(|event| event.kind == crate::app::EchoTimelineKindV1::LatestChunkRead)
        .map(|event| event.at_ns)
        .collect()
}

/// Worker handles whose counters carry a section log, and that log.
pub(super) fn counting_worker_with_log(
) -> (PaneState, PaneVtHandles, Arc<crate::app::guard_correlation::PaneSectionLog>) {
    let (mut pane, _) = pane_and_worker_handles();
    let stats = Arc::new(crate::app::frame_counters::VtFrameStats::default());
    let mut counters = crate::app::frame_counters::PaneFrameCounters::new(stats);
    let log = Arc::new(crate::app::guard_correlation::PaneSectionLog::new(11));
    counters.sections = Some(Arc::clone(&log));
    pane.frame_counters = Some(counters);
    let handles = PaneVtHandles::from_pane_state(&pane);
    (pane, handles, log)
}

/// Run one VT batch of `bytes` through pane 7's worker handles and return what it emitted.
pub(super) fn osc52_batch(bytes: &[u8]) -> Vec<UserEvent> {
    let (_pane, handles) = pane_and_worker_handles();
    // A private staging keeps sibling tests' held writes from exhausting this batch's slots.
    let staging = crate::app::osc52_stream::ClipboardStaging::with_budget(1 << 20, 1 << 20);
    let handles = handles.with_pane_id(7).with_clipboard_staging(staging);
    let mut emitted = Vec::new();
    process_pane_vt_batch_with(
        &handles,
        bytes,
        None,
        &mut None,
        &mut SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |event| emitted.push(event),
        Instant::now,
        |_| {},
    );
    emitted
}

/// A read in a VT batch posts its ticket, naming the worker's pane, and puts nothing on the
/// batch's reply path (the reply spool); a held read is not summarised as refused.
#[test]
fn read_becomes_a_ticket_before_any_reply() {
    let (_pane, handles) = pane_and_worker_handles();
    let staging = crate::app::osc52_stream::ClipboardStaging::with_budget(1 << 20, 1 << 20);
    let handles = handles.with_pane_id(7).with_clipboard_staging(staging);
    let mut emitted = Vec::new();
    let mut replies = Vec::new();
    process_pane_vt_batch_with(
        &handles,
        b"\x1b]52;c;?\x07",
        None,
        &mut None,
        &mut SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |event| emitted.push(event),
        Instant::now,
        |batch| replies.extend(batch),
    );
    assert!(replies.is_empty(), "a ticket, not a spool reply");
    let posted =
        emitted.iter().any(|event| matches!(event, UserEvent::ClipboardTicket { pane_id: 7, .. }));
    assert!(posted, "the ticket names the worker's pane");
    assert!(clip_writes(&emitted).is_empty(), "a read writes nothing");
    let refused = emitted.iter().any(|event| {
        matches!(event, UserEvent::ClipboardAttempts { attempts, .. }
            if attempts.refused > 0 || attempts.latest == Some(Osc52Refusal::Read))
    });
    assert!(!refused, "a held read is not summarised as refused");
}

/// A flood of reads in one batch never builds a reply submission past the reply spool's 32 KiB
/// record cap, which would latch the spool failed. The first read holds the pane's one ticket
/// (kept alive in the emitted events), so every other read's empty reply arrives, in order.
#[test]
fn read_reply_flood_stays_within_the_submission_cap() {
    let (_pane, handles) = pane_and_worker_handles();
    let staging = crate::app::osc52_stream::ClipboardStaging::with_budget(1 << 20, 1 << 20);
    let handles = handles.with_pane_id(7).with_clipboard_staging(staging);
    // 4,000 `cp` reads: 40 KB in, 72 KB of replies, more than two submissions' worth.
    let read_count = 4_000;
    let mut submissions: Vec<Vec<u8>> = Vec::new();
    let mut emitted = Vec::new();
    process_pane_vt_batch_with(
        &handles,
        b"\x1b]52;cp;?\x07".repeat(read_count),
        None,
        &mut None,
        &mut SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |event| emitted.push(event),
        Instant::now,
        |batch| submissions.push(batch),
    );
    assert!(submissions.iter().all(|batch| batch.len() <= 32 * 1024), "a submission over the cap");
    // Splits fall only between whole answers, so every submission starts a fresh reply.
    assert!(submissions.iter().all(|batch| batch.starts_with(b"\x1b]52;")), "an answer was split");
    let tickets =
        emitted.iter().filter(|event| matches!(event, UserEvent::ClipboardTicket { .. })).count();
    assert_eq!(tickets, 1, "one ticket per pane");
    let answered = read_count - tickets;
    assert_eq!(submissions.concat(), b"\x1b]52;c;\x1b\\\x1b]52;p;\x1b\\".repeat(answered));
}

/// Each event as `(pane, text)` for a write, so tests compare writes by their payload.
pub(super) fn clip_writes(events: &[UserEvent]) -> Vec<(u64, Option<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            UserEvent::ClipboardWrite { pane_id, job } => {
                Some((*pane_id, job.take().map(|job| job.text)))
            }
            _ => None,
        })
        .collect()
}

/// The events one batch of `bytes` emits through `handles`.
pub(super) fn program_batch(handles: &PaneVtHandles, bytes: &str) -> Vec<UserEvent> {
    let mut emitted = Vec::new();
    process_pane_vt_batch_with(
        handles,
        bytes.as_bytes(),
        None,
        &mut None,
        &mut SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |event| emitted.push(event),
        Instant::now,
        |_| {},
    );
    emitted
}

/// The progress reports `events` carry, in order.
pub(super) fn progress_reports(
    events: &[UserEvent],
) -> Vec<Option<sonicterm_vt::vt::ProgressReport>> {
    events
        .iter()
        .filter_map(|event| match event {
            UserEvent::ProgramProgress { report, .. } => Some(*report),
            _ => None,
        })
        .collect()
}

/// Names the test whose re-run, as a ConPTY child, writes program-state OSCs instead of testing.
#[cfg(windows)]
pub(super) const PROGRAM_OSC_CHILD: &str = "SONICTERM_PROGRAM_OSC_CHILD";

/// Turn VT output on for this process's console, so the OSC bytes reach ConPTY as sequences.
#[cfg(windows)]
pub(super) fn enable_vt_output() {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{
        GetConsoleMode, SetConsoleMode, CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    };
    let handle = HANDLE(std::io::stdout().as_raw_handle());
    let mut mode = CONSOLE_MODE(0);
    let read =
        // SAFETY: `handle` is this process's live stdout console handle and `mode` outlives the call.
        unsafe { GetConsoleMode(handle, &mut mode) };
    if read.is_ok() {
        let _ =
            // SAFETY: the same live handle; a failure leaves the console mode as it was.
            unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) };
    }
}

/// Write an `OSC 9;4` set, an OSC 9 and an OSC 777 notification, then the clear, 300 ms apart so
/// each change is its own read.
#[cfg(windows)]
pub(super) fn write_program_oscs() {
    use std::io::Write;
    #[cfg(windows)]
    enable_vt_output();
    let mut stdout = std::io::stdout().lock();
    let writes: [&[u8]; 3] = [
        b"\x1b]9;4;1;40\x07",
        b"\x1b]9;build done\x07\x1b]777;notify;CI;green\x07",
        b"\x1b]9;4;0\x07",
    ];
    for bytes in writes {
        let _ = stdout.write_all(bytes);
        let _ = stdout.flush();
        std::thread::sleep(Duration::from_millis(300));
    }
}
