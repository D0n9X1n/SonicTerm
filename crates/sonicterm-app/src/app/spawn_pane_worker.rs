//! The pane's VT worker, whose turns run on its own thread or on the PTY's reader.
//!
//! One [`VtWorker`] owns everything a turn needs. Its thread parses what is queued and keeps every
//! deadline. The reader takes the worker for a short chunk that arrives while nothing is queued, so a
//! program's question is answered without waking a second thread.

use super::*;
use crossbeam_channel::{Receiver, RecvTimeoutError, Select, Sender};
use sonicterm_io::pty::{PtyOutputChunk, PtyOutputProbe};

/// A pane's parser turn and what lives from one to the next.
struct VtWorker<Reply> {
    pane_id: u64,
    handles: PaneVtHandles,
    output: Receiver<PtyOutputChunk>,
    policy: Receiver<u64>,
    proxy: Option<EventLoopProxy<UserEvent>>,
    exit_probe: PtyChildExitProbe,
    unparsed: PtyOutputProbe,
    command_started: Option<Instant>,
    send_reply: Reply,
    flush: OutputFlush,
    history: HistoryBacklog,
    views: snapshot::SnapshotWorker,
    /// The reader ran a turn the worker's thread has not seen yet.
    moved: bool,
    /// When the program was first seen to be gone.
    gone_since: Option<Instant>,
    /// When output was last known to be on its way.
    last_output: Instant,
}

/// How long a program that has ended must stay silent before its pane is told. Windows' console can pass its
/// last words on after the exit.
const EXIT_GRACE: Duration = Duration::from_millis(20);

/// The longest its pane waits for that silence. Another program that shares the console may never be silent.
const EXIT_LIMIT: Duration = Duration::from_millis(250);

/// The worker, which whoever runs a turn locks. `None` once the pane's program has ended. It comes before
/// the parser and every other lock a turn takes. Nothing that holds one of those waits for the worker, and
/// the reader only tries it.
type Shared<Reply> = Arc<Mutex<Option<VtWorker<Reply>>>>;

/// What the worker's thread does after one of its turns.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Wait,
    Exit,
}

impl<Reply: FnMut(Vec<u8>)> VtWorker<Reply> {
    /// A worker for `pane`, whose replies go through `send_reply`. Takes the pane's display producer.
    fn for_pane(
        pane_id: u64,
        pane: &PaneState,
        pty: &PtyHandle,
        proxy: Option<EventLoopProxy<UserEvent>>,
        send_reply: Reply,
    ) -> Self {
        let handles = PaneVtHandles::from_pane_state(pane).with_pane_id(pane_id);
        // The staging keeps this receiver's sender while the worker lives, so it never disconnects.
        let policy = handles.kitty_clipboard.borrow().staging().register_policy_waker();
        Self {
            pane_id,
            output: pty.out_rx.clone(),
            policy,
            proxy,
            exit_probe: pty.child_exit_probe(),
            unparsed: pty.output_probe(),
            command_started: None,
            send_reply,
            flush: OutputFlush::new(pane_id, &handles),
            history: HistoryBacklog::default(),
            views: snapshot::SnapshotWorker::start(pane),
            handles,
            moved: false,
            gone_since: None,
            last_output: Instant::now(),
        }
    }

    /// How long the worker's thread may sleep from `now` when nothing arrives.
    fn wait(&self, now: Instant) -> Duration {
        let wait = self.history.wait(now, self.handles.clipboard_wait(now, self.flush.wait(now)));
        self.gone_since.map_or(wait, |_| wait.min(EXIT_GRACE))
    }

    /// Whether the pane is to be told at `now` that its program, once seen to be gone, has ended. That takes
    /// [`EXIT_GRACE`] without output, or [`EXIT_LIMIT`] in all. Either way no chunk may be left that is not
    /// parsed, also in the reader's hands: the pane's exit message would land in the middle of it.
    fn exit_due(&mut self, now: Instant) -> bool {
        let Some(gone) = self.gone_since else {
            // When: gone_since is None, the program still runs as far as anyone has seen.
            return false;
        };
        if !self.unparsed.is_drained() {
            // When: is_drained is false, that chunk is about to wake the worker.
            self.last_output = now;
            return false;
        }
        now.saturating_duration_since(gone.max(self.last_output)) >= EXIT_GRACE
            || now.saturating_duration_since(gone) >= EXIT_LIMIT
    }

    /// Parse `first` and what is queued behind it, then publish what is due. A caller on the reader
    /// thread is `inline`: it must get back to the pipe, so a pending search waits for the worker.
    fn parse(&mut self, first: PtyOutputChunk, inline: bool) {
        self.last_output = Instant::now();
        let Self {
            pane_id,
            handles,
            output,
            policy,
            proxy,
            command_started,
            send_reply,
            flush,
            history,
            views,
            ..
        } = self;
        let notify = || notify_output(handles, proxy.as_ref(), *pane_id);
        output::turn(first, output, policy, handles, Instant::now, |bytes, received_at| {
            let read_at = bytes.read_at();
            handles.count_output(bytes.len());
            history.receive(received_at);
            flush.receive(bytes.len(), received_at);
            handles.take_ready_output(Instant::now(), send_reply, |send_reply| {
                process_pane_vt_batch_and_publish(
                    handles,
                    bytes,
                    read_at,
                    command_started,
                    &mut flush.sync_latch,
                    proxy.as_ref(),
                    send_reply,
                );
            });
            flush.after_batch(handles, Instant::now(), || {
                let input_ready = || inline || !output.is_empty() || !policy.is_empty();
                views.flush_with_input(handles, input_ready, notify);
            });
        });
    }

    /// Serve whatever woke the worker's thread. `timed_out` tells that nothing did in the whole wait.
    fn serve(&mut self, timed_out: bool) -> Next {
        let moved = std::mem::take(&mut self.moved);
        let received = self.views.wait_for_input(
            &self.output,
            &self.policy,
            Duration::ZERO,
            &self.handles,
            &self.flush,
            || notify_output(&self.handles, self.proxy.as_ref(), self.pane_id),
        );
        match received {
            None => {
                // A policy or display wake also rechecks the clipboard deadlines.
                self.handles.settle_clipboard_intake(Instant::now(), &mut self.send_reply);
            }
            Some(Ok(chunk)) => self.parse(chunk, false),
            Some(Err(RecvTimeoutError::Timeout)) => {
                // After a wake or a reader turn the deadlines moved, so only wait again.
                if timed_out && !moved {
                    // Nothing moved, so the whole wait passed in silence.
                    self.quiet();
                }
            }
            Some(Err(RecvTimeoutError::Disconnected)) => {
                // When: received is Disconnected, flush the program's last output and report its exit.
                self.flush_last();
                return Next::Exit;
            }
        }
        // Asked after every wake, not only after silence: scrolling alone can keep the worker awake.
        if self.exit_due(Instant::now()) {
            // When: exit_due holds, the pane waits no longer, so what an open update held goes out too.
            self.flush_last();
            return Next::Exit;
        }
        Next::Wait
    }

    /// Publish what is pending, also when an open synchronized update still holds it.
    fn flush_last(&mut self) {
        let Self { pane_id, handles, proxy, flush, views, .. } = self;
        flush.on_disconnect(|| {
            let notify = || notify_output(handles, proxy.as_ref(), *pane_id);
            views.flush_with_input(handles, || false, notify);
        });
    }

    /// Nothing arrived until the deadline: publish trailing output, then use the pause.
    fn quiet(&mut self) {
        let Self {
            pane_id, handles, output, policy, proxy, send_reply, flush, history, views, ..
        } = self;
        let notify = || notify_output(handles, proxy.as_ref(), *pane_id);
        flush.on_quiet(handles, Instant::now(), || {
            let input_ready = || !output.is_empty() || !policy.is_empty();
            views.flush_with_input(handles, input_ready, notify);
        });
        handles.settle_clipboard_intake(Instant::now(), send_reply);
        history.on_quiet(&handles.parser, Instant::now(), || output.is_empty());
        // Elsewhere the end of the output tells it: only Windows keeps the PTY open after the exit.
        if cfg!(windows)
            && self.gone_since.is_none()
            && self.exit_probe.has_exited().unwrap_or(false)
        {
            // When: has_exited holds, only the console's last words can still come.
            self.gone_since = Some(Instant::now());
        }
    }

    /// Hand the display producer back, then report the exit.
    fn finish(self) {
        self.views.finish();
        report_pane_exit(self.proxy.as_ref(), &self.exit_probe, self.pane_id);
    }
}

/// Send this pane's output event through its current redraw target.
fn notify_output(handles: &PaneVtHandles, proxy: Option<&EventLoopProxy<UserEvent>>, pane_id: u64) {
    if let Some(proxy) = proxy {
        // An event loop exists to redraw for.
        send_pane_output(handles, proxy, pane_id);
    }
}

/// Parse `chunk` on the reader thread when the worker is idle, else give it back for the queue.
///
/// The worker takes a queued chunk only while it is locked. A queue that is empty under the lock
/// therefore holds nothing older than `chunk`, and no older chunk is still being parsed.
fn parse_inline<Reply: FnMut(Vec<u8>)>(
    shared: &Shared<Reply>,
    moved: &Sender<()>,
    chunk: PtyOutputChunk,
    queue_empty: &dyn Fn() -> bool,
) -> Option<PtyOutputChunk> {
    let Some(mut guard) = shared.try_lock() else {
        // When: try_lock fails, the worker is in a turn, whose end finds the queued chunk.
        return Some(chunk);
    };
    let Some(worker) = guard.as_mut().filter(|_| queue_empty()) else {
        // When: the worker has ended or queue_empty is false, an older chunk or nobody waits here.
        return Some(chunk);
    };
    let long_turn = worker.handles.clipboard_open()
        || worker.handles.parser.try_lock().is_none_or(|parser| parser.payload_open());
    if long_turn {
        // When: long_turn holds, a few bytes may wait for the parser or complete a large payload. That is for
        // the worker's thread; the reader goes on reading.
        return Some(chunk);
    }
    worker.parse(chunk, true);
    worker.moved = true;
    drop(guard);
    // The turn may have set an earlier deadline than the one the worker's thread sleeps until. A
    // full channel already holds a wake that comes after this turn.
    let _ = moved.try_send(());
    None
}

/// Start the VT worker with handles cloned from its completed pane.
pub(in crate::app) fn spawn_pane_workers(
    pane_id: u64,
    pane: &PaneState,
    proxy: Option<EventLoopProxy<UserEvent>>,
    vt_thread_name: &'static str,
) {
    let pty = pane.pty.as_ref().expect("pane worker requires a PTY");
    // Every clipboard read this worker admits binds the PTY it reads.
    pane.read_identity.set_incarnation(pty.incarnation());
    let send_reply = vt::reply_sink(pane_id, pty.input_sender(), pty.reply_sender());
    let worker = VtWorker::for_pane(pane_id, pane, pty, proxy, send_reply);
    let (output, policy) = (worker.output.clone(), worker.policy.clone());
    let display = worker.views.wakeups().clone();
    let mut wait = worker.wait(Instant::now());
    let shared = Arc::new(Mutex::new(Some(worker)));
    let (moved, deadline_moved) = crossbeam_channel::bounded(1);
    let (inline_worker, inline_moved) = (shared.clone(), moved.clone());
    pty.take_short_output(Box::new(move |chunk, queue_empty| {
        parse_inline(&inline_worker, &inline_moved, chunk, queue_empty)
    }));

    std::thread::Builder::new()
        .name(vt_thread_name.into())
        .spawn(move || {
            sonicterm_io::enter_interactive_thread();
            // Kept here so that a reader that ends first never leaves this channel disconnected.
            let _moved = moved;
            let mut ready = Select::new();
            ready.recv(&output);
            ready.recv(&policy);
            ready.recv(&display);
            let moved_index = ready.recv(&deadline_moved);
            loop {
                let woken = ready.ready_timeout(wait);
                if woken == Ok(moved_index) {
                    // When: woken is moved_index, a reader turn ran; only this thread takes its wake.
                    let _ = deadline_moved.try_recv();
                }
                let mut guard = shared.lock();
                let worker = guard.as_mut().expect("only this thread ends the worker");
                if worker.serve(woken.is_err()) == Next::Exit {
                    // When: serve returns Exit, the reader must find no worker before it is reported.
                    let worker = guard.take();
                    drop(guard);
                    if let Some(worker) = worker {
                        worker.finish();
                    }
                    break;
                }
                wait = worker.wait(Instant::now());
            }
        })
        .expect("spawn pane VT loop");
}

#[cfg(all(test, unix))]
#[path = "spawn_pane_worker_tests.rs"]
mod spawn_pane_worker_tests;
#[cfg(all(test, windows))]
#[path = "spawn_pane_worker_windows_tests.rs"]
mod spawn_pane_worker_windows_tests;
