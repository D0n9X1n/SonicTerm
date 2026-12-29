//! Per-pane runtime state: the parser, PTY handle, redraw target and command-event
//! queue, plus pane id allocation and hit testing.

use super::pane_overlay::{CopyRange, OverlayDemand, OverlayRequest, OverlayTarget, OverlayWork};
use super::pane_publication::{
    PanePublication, PaneView, PublishedView, RecoveryMarker, ViewKey, ViewProducer, ViewRequest,
};
use super::*;

static NEXT_PANE_ID: AtomicU64 = AtomicU64::new(1);

/// Allocate the next process-unique pane id.
// Ordering: `NEXT_PANE_ID.fetch_add` uses `Relaxed`; each caller needs a distinct
// id, and no other memory is published through this counter.
#[doc(hidden)]
pub fn next_pane_id() -> u64 {
    NEXT_PANE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Return the pane whose half-open rectangle contains `(point_x, point_y)`.
pub(super) fn pane_id_at_point(
    rects: &[(u64, sonicterm_ui::pane::Rect)],
    point_x: f32,
    point_y: f32,
) -> Option<u64> {
    rects.iter().find_map(|(id, rect)| rect.contains(point_x, point_y).then_some(*id))
}

/// Per-pane runtime state. The parser is shared with a per-pane VT thread
/// that drains the pty out-channel; the pty handle owns the writer side.
///
/// `redraw_target` identifies the window that owns the pane. The main thread
/// swaps the `WindowId` when a pane migrates to a torn-out child; VT workers
/// read the current id after coalescing and send a typed redraw event. Native
/// window APIs remain confined to the winit event-loop thread.
pub struct PaneState {
    /// Governor charges this pane holds, one per resource class.
    ///
    /// Committed reservations rather than repeated reserve/release: a pane's
    /// retention rises and falls continuously, and a release/re-reserve pair
    /// on every sample opens a window where the ledger disagrees with reality.
    /// `try_resize` moves a live charge in place, so the figure is never
    /// briefly wrong.
    ///
    /// Released by `Drop` when the pane is dropped, which is the same property
    /// that made the inline-media charge correct: there is no teardown site to
    /// forget.
    pub(crate) charges: HashMap<ResourceClass, sonicterm_resource::CommittedReservation>,
    /// This pane's owner in the governor hierarchy, below its window's.
    ///
    /// Assigned when the pane is inserted into a window rather than at
    /// construction: `PaneState::new` is called from a dozen sites that have
    /// no governor in scope, and threading one through all of them would be a
    /// larger change than the ownership it establishes.
    ///
    /// Held as an [`OwnerGuard`] so the owner closes when the pane drops.
    /// Declared *after* `charges` deliberately: Rust drops fields in
    /// declaration order, and `finish_close` refuses an owner that still holds
    /// charges, so the reservations must release first.
    pub(crate) owner: Option<OwnerGuard>,
    pub parser: Arc<Mutex<Parser>>,
    /// The UI owns demand and the committed projection; only the sole producer may freeze a view.
    pub(super) publication: PanePublication<PaneView>,
    pub(super) search_jobs: super::history_search::SearchJobs,
    /// Window-owned projection identity, independent of the output event's acknowledgement.
    pub(super) display: super::pane_lifecycle::DisplayLifecycle,
    /// Empty while the VT worker owns the producer. A local or held pane can borrow it without waiting.
    pub(super) view_producer: crossbeam_channel::Receiver<ViewProducer<PaneView>>,
    pub(super) return_producer: crossbeam_channel::Sender<ViewProducer<PaneView>>,
    /// Completed nonempty VT batches; travels with this pane across window transfers.
    pub(crate) output_generation: Arc<AtomicU64>,
    /// PTY output bytes received while `output_counting` is on; travels with the pane.
    pub(crate) output_bytes: Arc<AtomicU64>,
    /// Set while a shown strip lists `out`; off, the VT worker counts nothing.
    pub(crate) output_counting: Arc<std::sync::atomic::AtomicBool>,
    /// When the retention pass last measured and charged this pane; `None` until it has.
    pub(crate) charged_at: Option<std::time::Instant>,
    /// Last scheduler snapshot acknowledged by this pane's owning event-loop window.
    pub(crate) observed_output_generation: u64,
    /// Whether an output event for this pane is queued and not yet serviced; the VT worker
    /// sends one only while it is clear. Travels with this pane across window transfers.
    pub(crate) output_outstanding: Arc<std::sync::atomic::AtomicBool>,
    /// VT batches that rang the bell; the worker adds one per batch with any `BEL`.
    pub(crate) bells: Arc<AtomicU64>,
    /// `bells` when this pane's tab was last visited; only an activation writes it.
    pub(crate) acked_bells: u64,
    /// `bells` when the event loop last serviced this pane's output; more of them is a new ring.
    pub(crate) heard_bells: u64,
    /// Capture progress seen at the previous retention sample.
    ///
    /// A media capture holds its staging buffer until its terminator arrives,
    /// and the terminator is not guaranteed to — a killed transfer or dropped
    /// link leaves it pinned until the pane dies. The parser cannot tell that
    /// from a slow transfer, having no clock. The sampler has one, so it
    /// remembers what the capture had received last time and cancels only a
    /// capture that has not moved across consecutive samples.
    pub(crate) last_capture_progress: Option<usize>,
    /// How many consecutive samples have seen `last_capture_progress`
    /// unchanged.
    ///
    /// A count rather than a flag because one unchanged reading proves only
    /// one sample interval of silence, and a transfer merely slower than that
    /// interval reads as stalled — cancelling it costs the user a picture they
    /// were waiting for. Requiring the figure to hold still twice buys a
    /// second interval of evidence, so the threshold is the full
    /// `2 × RETENTION_SAMPLE_INTERVAL` the cancellation reports.
    pub(crate) capture_stall_samples: u8,
    pub pty: Option<PtyHandle>,
    /// Native teardown reservation follows the PTY across transfers and outlives direct PTY drop.
    pub(super) reap_slot: Option<sonicterm_resource::ReapSlot>,
    /// Latest unsent mouse position; fixed storage follows the pane across window transfers.
    pub(super) pending_pointer_motion: PendingPointerMotion,
    /// Whether a resize failure has been reported since the last success.
    pub(crate) resize_warned: std::sync::atomic::AtomicBool,
    pub redraw_target: Arc<Mutex<Option<WindowId>>>,
    /// Absolute row (scrollback-relative) that should appear at the top of
    /// the visible viewport. `None` = "follow the live tail" (default).
    ///
    /// A compatibility projection of the pane's private viewport anchor: it is
    /// rebased as history evicts rows, so a pinned row keeps the same text, and
    /// frames rewrite it before they read it. A direct write is adopted when the
    /// anchor next resolves it, not at assignment: a reader preview resolves it
    /// against the current eviction count, and the next frame or scrollback
    /// reload commits the pin there. Assigning the value it already holds is not
    /// observable; use [`PaneState::pin_viewport_top`] to repin immediately,
    /// even to the same row. The render layer clamps it to the live screen.
    pub viewport_top_abs: Option<u64>,
    /// Eviction identity behind `viewport_top_abs`; see `viewport_anchor`.
    pub(super) viewport_anchor: viewport_anchor::ViewportAnchor,
    /// Cached foreground-process identity/privilege plus the last probe time.
    ///
    /// The probe walks the whole process table, so it must not run on every
    /// render. The 500 ms title-refresh TTL keeps names and Windows elevation
    /// responsive without reviving the measured idle CPU regression.
    pub fg_proc_cache:
        Option<(std::time::Instant, Option<sonicterm_io::proc_info::ForegroundProcess>)>,
    /// This pane's entry in the App's foreground-probe map; dropping it removes the entry.
    pub(crate) fg_probe: Option<super::fg_probe::ProbeRegistration>,
    /// When this pane last set foreground demand: the event-loop-owned rate limit.
    pub(crate) fg_demanded_at: Option<Instant>,
    /// Test-only identity and exit flag, standing in for a real PTY.
    #[cfg(test)]
    pub(crate) test_foreground_source:
        Option<(sonicterm_io::proc_info::ProcessIdentity, sonicterm_io::pty::PtyExitObserved)>,
    /// Cross-thread queue populated by the VT loop when OSC 133 command
    /// lifecycle markers are parsed for this pane.
    pub command_events: Arc<Mutex<CommandQueue>>,
    /// A worker-owned queue's wake hint travels with the pane across window transfers.
    pub(super) command_pending: Option<Arc<super::command_events::CommandPending>>,
    /// The pane's prompt phase and last command, written only on the event loop by the drain.
    pub(crate) command_state: PaneCommandState,
    /// Per-pane DECTCEM cursor-visibility flag (`CSI ?25h/l`). Written
    /// by the VT loop, read by the render path for the active pane.
    /// **Per-pane (not per-window)** so the Arc travels with the pane
    /// when a tab is torn out into a new window — pre-fix the Arc
    /// lived on `WindowState`, so tear-out's destination got a fresh
    /// Arc and the moved pane's VT thread kept writing to an orphaned
    /// AtomicBool that nobody read. Init `true`.
    pub cursor_visible: Arc<std::sync::atomic::AtomicBool>,
    /// Whether the pane's program asked for a steady cursor with DECSCUSR, published by its VT
    /// worker; a steady cursor never blinks, so no blink frame is scheduled for it. Init `false`.
    pub cursor_steady: Arc<std::sync::atomic::AtomicBool>,
    /// Coherent keyboard modes, Kitty flags, and protocol epoch published after each parser batch.
    pub keyboard_input: Arc<AtomicU64>,
    /// Pointer-routing modes (`Parser::pointer_input_snapshot`) published after each parser batch,
    /// so pointer handlers route without taking the parser lock.
    pub pointer_input: Arc<std::sync::atomic::AtomicU8>,
    /// DECSET 5522 (paste events): the set bit and reset count (`Parser::paste_events_snapshot`),
    /// published after each parser batch so paste routing reads it without the parser lock.
    pub(crate) paste_events: Arc<AtomicU64>,
    /// The pane's OSC 22 pointer shape and its change count (`Parser::pointer_shape_snapshot`),
    /// published after each parser batch so the cursor decision reads it without the parser lock.
    pub pointer_shape: Arc<std::sync::atomic::AtomicU32>,
    /// Synchronized output (DEC 2026): resets, epoch and set bit in one word, published by the VT worker under the
    /// parser lock after each parser section; travels with this pane across window transfers.
    pub(crate) sync_word: Arc<AtomicU64>,
    /// When the current synchronized update stops holding: the epoch's low 16 bits above its
    /// `sync_clock` microseconds, so a reader can reject a deadline that is not its word's epoch.
    pub(crate) sync_deadline_word: Arc<AtomicU64>,
    /// The parser's monotonic count of synchronized-output resets, published with `sync_word`.
    pub(crate) sync_resets: Arc<AtomicU64>,
    /// The reset count a successful frame of this pane's window last showed; main thread only.
    /// A published reset count above it releases the pane for one frame.
    pub(crate) presented_sync_resets: u64,
    /// Decoded inline media images captured from terminal protocols.
    pub inline_images: Arc<super::media::InlineImageStore>,
    /// This pane's share of the process-wide inline-media total.
    ///
    /// Co-owned with the pane's VT worker. The worker ends when its shell
    /// exits, but the pane stays on screen with its images, so a charge held
    /// only by the worker would be released while the pixels are still
    /// retained. Held here so the charge is returned when the pane — and with
    /// it the image store — is actually dropped.
    pub(crate) inline_media_charge: media::SharedInlineMediaCharge,
    /// Counter handles shared with this pane's VT worker; `Some` only when the App's gate is on.
    pub(crate) frame_counters: Option<super::frame_counters::PaneFrameCounters>,
    /// The unique owner of this pane's guard-correlation log; dropping it with the pane closes the log.
    pub(crate) guard_correlation: Option<super::guard_correlation::CorrelationOwner>,
    /// Keep this pane after its process exits, even on a clean exit (`--hold`).
    pub(crate) hold_on_exit: bool,
    /// The file name of the program a direct launch started, which names the tab while nothing
    /// better (a folder or an OSC title) is known; `None` for a shell.
    pub(crate) launched_program: Option<String>,
    /// Whether the pane was started as a shell that waits for the user, not to run a command.
    pub(crate) interactive_shell: bool,
    /// Whether this pane's exit was already handled, so its status line is written once.
    pub(crate) exit_reported: bool,
    /// Who created this pane: the user, or an agent session through the control server. It
    /// lives on the pane, so it survives tab transfer and tear-out; agents may control their own
    /// panes by default.
    pub(crate) creator: crate::app::mcp::agents::PaneOwner,
    /// The OSC 7501 summary the tab marker reads; replaced only by a newer generation.
    pub(crate) program_status: sonicterm_vt::vt::StatusSummary,
    /// The window in which the pane was the frontmost window's focused pane when focus was last
    /// applied, so focus acknowledges its done and error records once, on the edge. It names the
    /// window, so a pane torn out into another window is a new edge there.
    pub(crate) status_focused: Option<WindowId>,
    /// When the user saw the pane, by the status clock, while its busy parser could not end the
    /// records seen; a later event ends them, wherever focus is by then.
    pub(crate) status_seen_at: Option<u64>,
    /// The parser's own flag for a held `done` or `error` record, set before its summary event
    /// reaches the App, so an acknowledgment never waits on that event.
    pub(crate) status_unseen: Arc<std::sync::atomic::AtomicBool>,
    /// The child process's exit status, set once when the exit is first handled, so a waiter on
    /// another thread reads it without the event loop.
    pub(crate) exit_status: Arc<std::sync::OnceLock<sonicterm_types::PaneExitStatus>>,
    /// Announced after each published output batch and after `exit_status` is set, so an MCP
    /// `wait_for` sleeps until the pane changes; travels with the pane across window transfers.
    pub(crate) change_signal: Arc<super::PaneSignal>,
    /// The first typing write the input queue admitted (keyboard, paste, IME, drop, broadcast,
    /// agent text and keys, never terminal replies or focus and pointer reports) since an agent run
    /// reset it to 0, as an `mcp::run::typing_stamp`. A run compares it with C.
    pub(crate) run_typed_at: Arc<AtomicU64>,
    /// When a typing write was last admitted; `None` before the first.
    pub(crate) last_input_at: Option<Instant>,
    /// Set while an agent's `run_command` owns the pane; every agent write checks it.
    pub(crate) agent_run: Arc<std::sync::atomic::AtomicBool>,
    /// What every OSC 52 read ticket from this pane binds; shared with its VT worker.
    pub(in crate::app) read_identity: Arc<super::osc52_read_ticket::ReadIdentity>,
}

#[derive(Debug, Clone)]
pub struct PaneCommandEvent {
    pub event: CommandEvent,
    pub at: Instant,
    pub duration: Option<Duration>,
}

/// A pane's bounded command-event queue and whether it dropped events since the last drain.
#[derive(Debug, Default)]
pub struct CommandQueue {
    /// Events in parse order, at most `MAX_PANE_COMMAND_EVENTS`.
    pub events: Vec<PaneCommandEvent>,
    /// The bound dropped older events since the drain last ran, so the state they would have set
    /// is unknown and the drain resets before applying the retained tail.
    pub overflowed: bool,
    /// The one command text this pane holds for its long-command notification: the newest C's
    /// text, with the instant of the D that ended it after a run of a second or more. The drain
    /// takes a stamped text and pairs it with that D; a new C replaces it.
    pub cmdline: Option<(sonicterm_grid::grid::CmdlineText, Option<Instant>)>,
}

impl std::ops::Deref for CommandQueue {
    type Target = Vec<PaneCommandEvent>;

    fn deref(&self) -> &Self::Target {
        &self.events
    }
}

impl std::ops::DerefMut for CommandQueue {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.events
    }
}

/// Where a pane's shell is, from its OSC 133 markers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommandPhase {
    /// No marker yet, or the markers since the last known state were lost. Never a prompt.
    #[default]
    Unknown,
    /// The shell showed its prompt (`A` or `B`, or `D`): the only confirmed prompt state.
    Prompt,
    /// A command started (`C`) at this instant and has not ended.
    Running {
        /// When the VT worker parsed the `C` marker.
        started_at: Instant,
    },
}

/// How the pane's last command ended. No exit code is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastCommand {
    /// When it ended: the `D` marker, or the `A` that followed a command without `D`.
    pub ended_at: Instant,
    /// How long it ran; `None` for a `D` with no preceding `C`.
    pub duration: Option<Duration>,
    /// It ended without `D` (a new prompt started while it was running).
    pub abandoned: bool,
}

/// A pane's prompt phase and last command, kept per pane so background panes and panes that move
/// to another tab or window keep theirs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaneCommandState {
    /// Where the shell is.
    pub phase: CommandPhase,
    /// How the last command ended, if one did since the state was last known.
    pub last: Option<LastCommand>,
}

impl PaneCommandState {
    /// Apply one marker, in parse order.
    pub fn apply(&mut self, event: &PaneCommandEvent) {
        match event.event {
            CommandEvent::PromptStart => {
                if let CommandPhase::Running { started_at } = self.phase {
                    // A new prompt while running: the command ended without `D`.
                    self.last = Some(LastCommand {
                        ended_at: event.at,
                        duration: Some(event.at.saturating_duration_since(started_at)),
                        abandoned: true,
                    });
                }
                self.phase = CommandPhase::Prompt;
            }
            CommandEvent::PromptEnd => self.phase = CommandPhase::Prompt,
            CommandEvent::CmdStart => self.phase = CommandPhase::Running { started_at: event.at },
            CommandEvent::CmdEnd(_) => {
                self.phase = CommandPhase::Prompt;
                self.last = Some(LastCommand {
                    ended_at: event.at,
                    duration: event.duration,
                    abandoned: false,
                });
            }
        }
    }

    /// Forget everything: the markers that set it were lost.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

impl PaneState {
    /// Build a pane around an existing parser and optional PTY, charging its
    /// inline media to the process-default pool.
    ///
    /// The governor owner is left unset here and assigned when the pane is
    /// inserted into a window, so a pane that is built but never inserted
    /// registers no owner to close.
    #[doc(hidden)]
    pub fn new(parser: Arc<Mutex<Parser>>, pty: Option<PtyHandle>) -> Self {
        Self::new_with_media_pool(parser, pty, &media::InlineMediaPool::process_default())
    }

    /// Build a pane whose inline media charges `media_pool`.
    ///
    /// App pane creators pass the app's pool; a test that measures media
    /// budgets passes a private one, so panes other tests create cannot change
    /// what it observes.
    pub(crate) fn new_with_media_pool(
        parser: Arc<Mutex<Parser>>,
        pty: Option<PtyHandle>,
        media_pool: &Arc<media::InlineMediaPool>,
    ) -> Self {
        let (keyboard_input, pointer_input, pointer_shape, paste_events, sync_state, status_unseen) = {
            let parser = crate::app::frame_counters::lock_parser(&parser);
            (
                parser.keyboard_input_snapshot(),
                parser.pointer_input_snapshot(),
                parser.pointer_shape_snapshot(),
                parser.paste_events_snapshot(),
                parser.synchronized_output(),
                parser.program_status_unseen_flag(),
            )
        };
        let (publication, producer) = PanePublication::new();
        let (return_producer, view_producer) = crossbeam_channel::bounded(1);
        return_producer.try_send(producer).expect("empty producer slot");
        let mut pane = Self {
            display: Default::default(),
            search_jobs: publication.search_jobs(),
            publication,
            view_producer,
            return_producer,
            // Assigned when the pane is inserted into a window.
            owner: None,
            charges: HashMap::new(),
            parser,
            output_generation: Arc::new(AtomicU64::new(0)),
            output_bytes: Arc::new(AtomicU64::new(0)),
            output_counting: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            charged_at: None,
            observed_output_generation: 0,
            output_outstanding: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            bells: Arc::new(AtomicU64::new(0)),
            acked_bells: 0,
            heard_bells: 0,
            last_capture_progress: None,
            capture_stall_samples: 0,
            pty,
            reap_slot: None,
            pending_pointer_motion: PendingPointerMotion::default(),
            resize_warned: std::sync::atomic::AtomicBool::new(false),
            redraw_target: Arc::new(Mutex::new(None)),
            viewport_top_abs: None,
            viewport_anchor: viewport_anchor::ViewportAnchor::default(),
            fg_proc_cache: None,
            fg_probe: None,
            fg_demanded_at: None,
            #[cfg(test)]
            test_foreground_source: None,
            command_events: Arc::new(Mutex::new(CommandQueue::default())),
            command_pending: None,
            command_state: PaneCommandState::default(),
            cursor_visible: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            cursor_steady: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            keyboard_input: Arc::new(AtomicU64::new(keyboard_input)),
            pointer_input: Arc::new(std::sync::atomic::AtomicU8::new(pointer_input)),
            pointer_shape: Arc::new(std::sync::atomic::AtomicU32::new(pointer_shape)),
            paste_events: Arc::new(AtomicU64::new(paste_events)),
            sync_word: Arc::new(AtomicU64::new(super::spawn_pane::sync_word_of(sync_state))),
            sync_deadline_word: Arc::new(AtomicU64::new(super::spawn_pane::initial_sync_deadline(
                sync_state,
            ))),
            sync_resets: Arc::new(AtomicU64::new(sync_state.resets)),
            presented_sync_resets: sync_state.resets,
            inline_images: Arc::default(),
            inline_media_charge: media_pool.new_charge(),
            frame_counters: None,
            guard_correlation: None,
            hold_on_exit: false,
            launched_program: None,
            interactive_shell: false,
            exit_reported: false,
            creator: crate::app::mcp::agents::PaneOwner::User,
            program_status: sonicterm_vt::vt::StatusSummary::default(),
            status_focused: None,
            status_seen_at: None,
            status_unseen,
            exit_status: Arc::new(std::sync::OnceLock::new()),
            change_signal: Arc::default(),
            run_typed_at: Arc::new(AtomicU64::new(0)),
            last_input_at: None,
            agent_run: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            read_identity: Arc::default(),
        };
        // A live worker takes the sole producer immediately after construction. Establish the
        // initial projection first; workerless panes seed when the window gives them visibility.
        if pane.pty.is_some() {
            pane.activate_display();
        }
        pane
    }

    fn owns_view(&self, key: ViewKey) -> bool {
        // Tab numbering revokes clipboard consent, not the display binding. A staged viewport
        // may still lend the prior geometry, but a detached or replaced pane never may.
        let current = self.display_key();
        current.incarnation == key.incarnation && current.owner_epoch == key.owner_epoch
    }

    /// Stage a viewport without recapturing the field on redraw.
    pub(super) fn request_view(&mut self, key: ViewKey) {
        if self.owns_view(key) {
            self.stage_view(key, self.publication.overlay_for(key), false);
        }
    }

    /// Call on field, focus, selection and copy-mode changes, outside rendering. Passing no active
    /// overlay revokes the seed. Bind the tab's live field before taking a snapshot for this pane.
    pub(super) fn request_overlay_view(
        &mut self,
        key: ViewKey,
        pane_id: u64,
        search: Option<&mut sonicterm_ui::search::SearchState>,
        selection_epoch: u64,
        selection: Option<Selection>,
        copy_range: Option<CopyRange>,
    ) {
        self.request_overlay_for_status(
            key,
            pane_id,
            search,
            selection_epoch,
            (selection, copy_range),
            true,
        );
    }

    /// Bind the window's selection and copy range together with its current extent policy.
    pub(super) fn request_overlay_for_status(
        &mut self,
        key: ViewKey,
        pane_id: u64,
        mut search: Option<&mut sonicterm_ui::search::SearchState>,
        selection_epoch: u64,
        ranges: (Option<Selection>, Option<CopyRange>),
        counts_selection: bool,
    ) {
        let (selection, copy_range) = ranges;
        if !self.owns_view(key) {
            // When: key belongs to a previous owner, the request cannot rebind a live field.
            return;
        }
        if let Some(field) = search.as_deref_mut() {
            field.bind_pane(pane_id);
        }
        let search = search.as_deref();
        let overlay = if search.is_none() && selection.is_none() && copy_range.is_none() {
            None
        } else if let Some(active) = self.publication.overlay_for(key).filter(|active| {
            active.matches(
                pane_id,
                search,
                selection_epoch,
                selection,
                copy_range,
                counts_selection,
            )
        }) {
            // When: active still matches the UI inputs, preserve an in-flight capture and its credit.
            Some(active)
        } else {
            // When: overlay_for has no matching demand, copy the query and share its scanned ranges.
            let mut request =
                OverlayRequest::capture(search, selection_epoch, selection, copy_range);
            request.counts_selection = counts_selection;
            let stats = self.frame_counters.as_ref().map(|counters| Arc::clone(&counters.vt));
            Some(Arc::new(OverlayDemand::new(pane_id, request, stats)))
        };
        // Repeating unchanged overlay inputs must not replace a pending thumb with the
        // viewport still on screen. An actual edit or owner change supersedes its demand.
        if self.publication.pending_thumb().is_some_and(|request| {
            let base = ViewKey { viewport_write: request.anchor.write_generation(), ..request.key };
            base == key && request.same_overlay(&overlay)
        }) {
            // When: pending_thumb already carries this overlay, keep the producer's current credit.
            return;
        }
        self.stage_view(key, overlay, self.publication.pending_refit());
    }

    /// Unscoped marker input is reserved for standalone publication fixtures.
    #[cfg(test)]
    pub(super) fn request_recovery_marker(
        &mut self,
        key: ViewKey,
        pane_id: u64,
        marker: Option<&str>,
    ) {
        self.set_recovery_marker(key, pane_id, marker, None);
    }

    /// Preserve the active overlay and leave a press's pending write to its owning window.
    pub(super) fn set_recovery_marker(
        &mut self,
        key: ViewKey,
        pane_id: u64,
        marker: Option<&str>,
        scope: Option<&std::sync::Weak<()>>,
    ) {
        if key != self.display_key()
            || self.publication.requested_view().is_none()
            || self.publication.pending_thumb().is_some()
            || pane_id == 0
            || marker == Some("")
        {
            // When: requested_view is absent or pending_thumb owns the credit, wait for the next proof tick.
            return;
        }
        if let Some(bound) = self.publication.raw_marker_for(key) {
            // When: raw_marker_for finds even an expired scope, only its issuer may withdraw it.
            let same = RecoveryMarker::same_scope(bound.scope.as_ref(), scope);
            if bound.pane != pane_id
                || (marker.is_none() && !same)
                || (same && marker == Some(bound.text.as_ref()))
            {
                // When: bound belongs to another pane, withdrawal targets another scope or marker is unchanged, preserve demand.
                return;
            }
        } else if marker.is_none() {
            // When: no owner marker exists, withdrawal must not create demand for a hidden pane.
            return;
        }
        self.publication.request_owner_view(ViewRequest {
            key,
            anchor: self.viewport_anchor,
            top: self.viewport_top_abs,
            force_refit: self.publication.pending_refit(),
            overlay: self.publication.overlay_for(key),
            recovery_marker: marker.map(|text| RecoveryMarker {
                pane: pane_id,
                text: Arc::from(text),
                scope: scope.cloned(),
            }),
        });
    }

    /// Stage current owner inputs; only a forced refit may release held geometry.
    pub(super) fn stage_view(
        &mut self,
        key: ViewKey,
        overlay: Option<Arc<OverlayDemand>>,
        force_refit: bool,
    ) {
        self.publication.request_owner_view(ViewRequest {
            key,
            anchor: self.viewport_anchor,
            top: self.viewport_top_abs,
            overlay,
            force_refit,
            recovery_marker: self.publication.marker_for(key),
        });
    }

    /// Apply only the exact committed overlay. An error means stale or absent demand; work is returned once.
    pub(super) fn apply_view_overlay(
        &self,
        key: ViewKey,
        view: &Arc<PublishedView<PaneView>>,
        target: OverlayTarget<'_>,
    ) -> Result<Option<Arc<OverlayWork>>, ()> {
        if !self.owns_view(key) {
            // When: key has been revoked, even a held commit cannot update the new owner.
            return Err(());
        }
        self.publication.apply_overlay(key, view, target)
    }

    /// Commit the matching replacement and return build credit to its producer.
    pub(super) fn take_ready_view(&mut self, key: ViewKey) -> Option<Arc<PublishedView<PaneView>>> {
        self.owns_view(key).then(|| self.publication.take_ready(key)).flatten()
    }

    /// Borrow the previously committed projection while a new viewport is being staged.
    pub(super) fn committed_view(&self, key: ViewKey) -> Option<&Arc<PublishedView<PaneView>>> {
        self.publication.committed(key).filter(|_| self.owns_view(key))
    }

    /// Revoke demand and release both views when hidden or detached from an owner.
    pub(super) fn deactivate_view(&mut self) {
        self.change_signal.cancel_local_view();
        self.change_signal.cancel_local_clearance();
        self.publication.deactivate();
    }

    /// Permanently revoke this pane's display before its transport is retired.
    pub(super) fn close_view(&mut self) {
        self.change_signal.cancel_local_view();
        self.change_signal.cancel_local_clearance();
        self.publication.close();
    }

    /// Decode the pointer-routing modes the VT worker last published, without the parser lock.
    // Ordering: pointer_input loads Relaxed; one store carries every bit, and pointer events and mode changes are unordered anyway.
    pub(crate) fn pointer_modes(&self) -> sonicterm_vt::vt::PointerModes {
        sonicterm_vt::vt::PointerModes::from_bits(
            self.pointer_input.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// The paste-events word the VT worker last published, without the parser lock: bit 0 is
    /// DECSET 5522, the bits above count its resets.
    // Ordering: paste_events loads Relaxed; one store carries the whole word, and a grant compares
    // it again at use, so a stale read only sends text or asks for consent.
    pub(crate) fn paste_events_mode(&self) -> u64 {
        self.paste_events.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The pointer shape the VT worker last published, without the parser lock.
    // Ordering: pointer_shape loads Relaxed; one store carries the shape and its change count.
    pub(crate) fn pointer_shape(&self) -> sonicterm_vt::vt::PointerShape {
        sonicterm_vt::vt::pointer_shape_of_snapshot(
            self.pointer_shape.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// Test-only: publish the keyboard, pointer, pointer-shape and paste-events snapshots of `parser`, which the
    /// caller holds, as the VT worker does after a batch.
    // Ordering: keyboard_input, pointer_input, pointer_shape and paste_events store Relaxed self-contained snapshots.
    #[doc(hidden)]
    pub fn __test_publish_input_modes(&self, parser: &Parser) {
        self.keyboard_input
            .store(parser.keyboard_input_snapshot(), std::sync::atomic::Ordering::Relaxed);
        self.pointer_input
            .store(parser.pointer_input_snapshot(), std::sync::atomic::Ordering::Relaxed);
        self.pointer_shape
            .store(parser.pointer_shape_snapshot(), std::sync::atomic::Ordering::Relaxed);
        self.paste_events
            .store(parser.paste_events_snapshot(), std::sync::atomic::Ordering::Relaxed);
    }

    /// Resize this pane's PTY, whose cells are `cell_px` pixels wide and high, reporting the first
    /// failure of a failing run.
    ///
    /// The grid is already resized and stays committed when the native call
    /// fails; there is no rollback and no automatic retry.
    ///
    /// Callers send every size, also an unchanged one: the PTY itself skips a size it already has, and only
    /// it knows of one that failed or of a new cell size.
    // Ordering: `resize_warned` uses `Relaxed`; it gates one log line and guards no other state.
    pub(super) fn resize_pty(&self, pane_id: u64, cols: u16, rows: u16, cell_px: (u16, u16)) {
        let Some(pty) = self.pty.as_ref() else {
            // When: `self.pty` is `None`, this pane has no native geometry to resize.
            return;
        };
        let Err(error) = (pty.resize)(cols, rows, cell_px) else {
            // When: the resize applied, clear the latch so a later failure reports again.
            self.resize_warned.store(false, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        // Report only the first failure of a run; a later success clears the latch.
        if !self.resize_warned.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(target: "sonicterm_app::app", pane_id, cols, rows, %error, "pty resize failed");
        }
    }
}
