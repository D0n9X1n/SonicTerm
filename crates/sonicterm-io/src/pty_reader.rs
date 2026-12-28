use super::*;

pub(super) fn send_pty_output(
    tx: &Sender<Incoming>,
    cancel: &Receiver<()>,
    chunk: Incoming,
) -> bool {
    crossbeam_channel::select! {
        send(tx, chunk) -> result => result.is_ok(),
        recv(cancel) -> _ => false,
    }
}

/// Where a reader that makes several native reads for one chunk leaves the time of the last one
/// that found bytes.
pub(super) type ArrivalTime = Arc<Mutex<Option<Instant>>>;

/// The time each chunk carries, fixed for the reader's life.
pub(super) enum ReadStamp {
    /// None.
    Off,
    /// When the read returned.
    #[cfg_attr(unix, allow(dead_code))]
    Returned,
    /// When the source's newest byte was read, which can be before the read returned.
    #[cfg_attr(not(unix), allow(dead_code))]
    Arrived(ArrivalTime),
}

impl ReadStamp {
    /// The time of the chunk whose read just returned.
    fn now(&self) -> Option<Instant> {
        match self {
            Self::Off => None,
            Self::Returned => Some(Instant::now()),
            Self::Arrived(arrival) => arrival.lock().take().or_else(|| Some(Instant::now())),
        }
    }
}

/// Pump `reader` into `tx` on a dedicated thread, giving each chunk the time `stamp` names. A short
/// chunk with none queued before it is offered to `direct` first.
pub(super) fn spawn_reader_thread(
    reader: Box<dyn Read + Send>,
    tx: Sender<Incoming>,
    cancel: Receiver<()>,
    meter: Arc<QueuedOutputMeter>,
    stamp: ReadStamp,
    direct: DirectOutput,
) -> PtyIoThread {
    spawn_reader_thread_with(reader, tx, cancel, meter, stamp, direct, || {}, || {})
}

/// As [`spawn_reader_thread`], with `after_read` run right after each successful nonempty read is
/// stamped and before the bytes are split, charged or sent, and `before_refill` run right before a
/// refill reserves its ring; tests delay construction, or release every view, through them.
#[allow(clippy::too_many_arguments)]
fn spawn_reader_thread_with(
    mut reader: Box<dyn Read + Send>,
    tx: Sender<Incoming>,
    cancel: Receiver<()>,
    meter: Arc<QueuedOutputMeter>,
    stamp: ReadStamp,
    direct: DirectOutput,
    mut after_read: impl FnMut() + Send + 'static,
    mut before_refill: impl FnMut() + Send + 'static,
) -> PtyIoThread {
    let (done_tx, done) = crossbeam_channel::bounded(1);
    let handle = thread::Builder::new()
        .name("sonic-pty-reader".into())
        .spawn(move || {
            let _active = ActivePtyIoThread::enter();
            crate::enter_interactive_thread();
            // 64 KiB ring. We `split_to` the filled prefix into a `Bytes`
            // (refcounted view into the same allocation) on each read and
            // send it downstream. Once consumers drop their `Bytes`, the
            // next `reserve` call reclaims the original allocation in-place
            // — no per-read heap alloc, no `to_vec`. Replaces the previous
            // `[u8; 8192]` stack buffer + `buf[..n].to_vec()` pattern that
            // allocated once per read (and the reader can fire thousands of
            // reads per second under `cat largefile`).
            const RING_CAP: usize = PTY_READ_RING_BYTES;
            // Keep at least one full PTY chunk (typical kernel pipe buffer
            // is 4–16 KiB) of headroom before each read to avoid forcing a
            // realloc mid-read.
            const READ_HEADROOM: usize = 8 * 1024;
            let mut buf = BytesMut::with_capacity(RING_CAP);
            // The whole allocation, not the unsplit remainder. `split` hands
            // out views into one buffer and shrinks `buf`'s window; the memory
            // behind an earlier view is not reclaimable while any view lives,
            // so a charge computed from the shrunken window would undercount
            // the ring by everything already handed out. Sampled straight
            // after each `reserve`, when the window is the allocation.
            let mut ring_bytes = buf.capacity();
            // Weak, so the charge for the ring we are filling lives exactly as
            // long as some chunk still views into it. Holding an `Arc` here
            // would keep an emptied queue charged for a ring nobody is waiting
            // on; upgrading tells us whether this ring is already charged.
            let mut ring_charge: std::sync::Weak<RingCharge> = std::sync::Weak::new();
            loop {
                if cancel.try_recv().is_ok() {
                    // When: `cancel` fired during a turn on this thread, teardown found no read to interrupt,
                    // and the next one could block for good.
                    break;
                }
                // `buf`'s length is the initialized window the next read fills: every byte of it
                // was zeroed once at a refill or written by an earlier read, and none was handed
                // out. Refill only when that window is shorter than one PTY chunk.
                if buf.len() < READ_HEADROOM {
                    // The short tail holds no data, only bytes never handed out; drop it so a
                    // `reserve` can reclaim the ring once downstream drops its views, otherwise
                    // it allocates a fresh one and drops our half of the previous ring.
                    buf.clear();
                    before_refill();
                    buf.reserve(RING_CAP);
                    // Either way the bytes we hand out from here belong to a
                    // different ring than the charge above describes.
                    ring_bytes = buf.capacity();
                    ring_charge = std::sync::Weak::new();
                    // `Read` requires an initialised destination slice (passing `MaybeUninit`
                    // bytes through a `&mut [u8]` cast is UB even though most impls never read
                    // from it), so zero the new window once per ring rather than once per read.
                    let window = buf.capacity();
                    buf.resize(window, 0);
                }
                // When: `reader` data publishes its initialized prefix; EOF or error stops the pump.
                match reader.read(&mut buf[..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        // Taken before any split, charge or send.
                        let read_at = stamp.now();
                        after_read();
                        // Only the `n` bytes the read reported leave; the rest of the window stays
                        // initialized in `buf` for the next read to overwrite.
                        let chunk = buf.split_to(n).freeze();
                        // Reuse this ring's charge if any queued view still
                        // holds it, so one allocation is counted once however
                        // many views come out of it.
                        let charge = match ring_charge.upgrade() {
                            Some(existing) => existing,
                            None => {
                                let fresh = RingCharge::new(ring_bytes, &meter);
                                ring_charge = Arc::downgrade(&fresh);
                                fresh
                            }
                        };
                        let chunk = PtyOutputChunk::new(chunk, charge, &meter, read_at);
                        let Some(chunk) = direct.offer(chunk, &|| tx.is_empty()) else {
                            // When: offer took the chunk, it is parsed and nothing is left to queue.
                            continue;
                        };
                        if !send_pty_output(&tx, &cancel, chunk) {
                            // When: `send_pty_output` reports cancellation or disconnection, stop the reader pump.
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                        // A signal `Interrupted` the read before it published anything; the window
                        // is unchanged, so the retry reads into the same room.
                        if cancel.try_recv().is_ok() {
                            // When: `cancel` fired, the pane is being torn down, so no retry.
                            break;
                        }
                    }
                    Err(e) => {
                        if cancel.try_recv().is_err() {
                            tracing::warn!("pty read error: {e}");
                        }
                        break;
                    }
                }
            }
            direct.clear();
            let _ = done_tx.send(());
        })
        // PANIC: thread::Builder::spawn only fails on OS-level resource
        // exhaustion (out of memory / out of process handles). At terminal
        // startup we cannot meaningfully recover — propagating a Result up
        // through `spawn_pane` would land on the same `expect`. Documented.
        .expect("spawn pty reader");
    PtyIoThread { handle: Some(handle), done, failed: false }
}

#[cfg(test)]
#[path = "pty_reader_tests.rs"]
mod pty_reader_tests;
