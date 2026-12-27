//! Bounded reply FIFO: a fixed resident tier, then private temporary spill storage with a disk budget.
//!
//! Complete submissions remain indivisible across UI writer turns. Live spilled bytes are capped at
//! [`SPILL_BUDGET_BYTES`]; a submission past the cap is refused alone and counted, and the spool
//! stays usable. Consumed disk prefixes are compacted away once they dominate the file, so the file
//! never grows past twice the budget plus one record.

use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;

use crate::reply_spill_pool::{SpillCharge, SpillPool};

const RAM_BYTES: usize = 64 * 1024;
const CHUNK_BYTES: usize = 32 * 1024;
const HEADER_BYTES: usize = 4;
/// Most unconsumed spilled bytes (records and their headers) one pane's replies may hold on disk.
/// A program that issues queries forever and never reads its input reaches it; finite bursts,
/// such as 512 full-size replies written before the program reads, stay below it.
pub const SPILL_BUDGET_BYTES: u64 = 16 * 1024 * 1024;
/// Smallest consumed prefix worth compacting; below it the file keeps its prefix until it drains.
const COMPACT_MIN_BYTES: u64 = 1024 * 1024;
/// Bytes copied per step while compacting, so no allocation grows with the backlog.
const COMPACT_CHUNK_BYTES: usize = 64 * 1024;

/// Cloneable ordered reply sender with 64 KiB resident storage and private disk spill.
///
/// Submit complete protocol replies outside parser/grid locks. Each submission
/// is at most 32 KiB and remains indivisible when interleaved with UI input.
/// Admission may perform synchronous file I/O, but never waits for native PTY
/// capacity: one record write plus, amortised, one copy of each live byte per compaction.
/// Live spilled bytes are capped at [`SPILL_BUDGET_BYTES`], and every spool's file length counts
/// against one shared [`SpillPool`]; a submission past either fails with a [`ReplyBudgetExceeded`]
/// error ([`is_budget_refusal`]), is dropped alone, and leaves the spool usable.
/// Writer reads use at most 32 KiB plus a header of scratch and a 32 KiB output.
#[derive(Clone)]
pub struct PtyReplySender {
    pub(crate) observer: Arc<crate::input_observer::Observer>,
    state: Arc<Mutex<SpoolState>>,
    closed: Arc<AtomicBool>,
    wake: Sender<()>,
    stats: Arc<SpoolCounters>,
    /// Read only when a send finds the lock taken; the spool's compactions read the same clock.
    clock: SpoolClock,
    /// The writer's turn at the native input, and the way past it when nothing is queued.
    direct: Arc<Mutex<DirectInput>>,
}

/// Writes what the native input takes at once, without waiting, and returns how much that was.
pub(crate) type WriteNow = Box<dyn FnMut(&[u8]) -> io::Result<usize> + Send>;

/// The native input as replies share it. Whoever writes holds the lock, so no message is split by
/// another. The writer takes it before it empties the spool, so an empty spool under this lock
/// means every earlier reply is written.
#[derive(Default)]
pub(crate) struct DirectInput {
    /// Absent until the PTY is wired, after the writer ended, and in tests without one.
    write_now: Option<WriteNow>,
    /// What else waits for the writer: admitted input bytes, and the sensitive-reply slot.
    waiting: Option<(Arc<AtomicUsize>, Receiver<crate::pty::SensitiveReply>)>,
    /// The writer's own count of messages, which a reply written whole joins.
    progress: Option<Arc<crate::pty::PtyWriterProgress>>,
    /// The end of a reply the input took only in part. It goes before anything else.
    rest: Vec<u8>,
}

impl DirectInput {
    /// Whether the writer owes a turn to something other than a queued reply, or the pane retired:
    /// then the writer decides, as for every other message.
    // Ordering: input_bytes Relaxed; input admitted after this check goes after this reply.
    fn owes_turn(&self) -> bool {
        !self.rest.is_empty()
            || self.progress.as_ref().is_some_and(|progress| progress.is_closing())
            || self.waiting.as_ref().is_some_and(|(input_bytes, sensitive)| {
                input_bytes.load(Ordering::Relaxed) > 0 || !sensitive.is_empty()
            })
    }

    /// Write `bytes` if the input takes them now. False leaves them to the writer thread, which
    /// also sees and reports any failure.
    fn write(&mut self, bytes: &[u8]) -> bool {
        if self.owes_turn() {
            // When: owes_turn holds, a key or the end of a reply goes first.
            return false;
        }
        let Some(write_now) = self.write_now.as_mut() else {
            // When: write_now is absent, only the writer thread reaches the input.
            return false;
        };
        let taken = write_now(bytes).unwrap_or(0);
        if taken > 0 {
            self.rest.extend_from_slice(&bytes[taken..]);
            if let Some(progress) = self.progress.as_ref().filter(|_| self.rest.is_empty()) {
                progress.count_message();
            }
        }
        taken > 0
    }

    /// Whether the end of a reply is still owed to the input.
    pub(crate) fn owes_rest(&self) -> bool {
        !self.rest.is_empty()
    }
}

impl std::fmt::Debug for PtyReplySender {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("PtyReplySender").field("stats", &self.stats).finish_non_exhaustive()
    }
}

/// The clock a spool times its rare paths with: compaction, and a send that found the lock taken.
type SpoolClock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// A compaction slower than this logs one warning per pane.
const SLOW_COMPACTION: Duration = Duration::from_millis(50);

/// Whole microseconds in `duration`, saturating.
fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// Backlog counters shared by every clone of one pane's sender.
#[derive(Debug, Default)]
struct SpoolCounters {
    /// Submissions refused because the spill budget was full.
    dropped_replies: AtomicU64,
    /// Largest number of live spilled bytes seen.
    peak_live_bytes: AtomicU64,
    /// Live spilled bytes after the last operation; published under the spool lock and read without it.
    live_bytes: AtomicU64,
    /// Bytes the resident tier holds allocated after the last operation (its capacity, which
    /// outlives a drain), published like `live_bytes`.
    resident_bytes: AtomicU64,
    /// Bytes of a direct reply the input has not taken yet, stored under the `direct` lock.
    owed_bytes: AtomicU64,
    /// Compactions run, their summed and longest duration in microseconds.
    compactions: AtomicU64,
    compact_us_total: AtomicU64,
    compact_us_max: AtomicU64,
    /// The longest a send waited for the spool lock, whoever held it, in microseconds.
    send_lock_wait_us_max: AtomicU64,
    /// Whether this pane already warned about a slow compaction.
    warned_slow_compaction: AtomicBool,
}

impl SpoolCounters {
    /// Publish `state`'s live spill and resident allocation, so `stats` never takes the spool lock.
    // Ordering: live_bytes and resident_bytes Relaxed; sampled gauges that publish no other data.
    fn publish(&self, state: &SpoolState) {
        self.live_bytes.store(state.live_spill_bytes(), Ordering::Relaxed);
        self.resident_bytes.store(state.ram.capacity() as u64, Ordering::Relaxed);
    }
}

/// The error a reply carries when the spill budget refused it. A native filesystem quota failure
/// also has `ErrorKind::QuotaExceeded` but latches the spool; only this type means "dropped alone".
#[derive(Debug)]
pub struct ReplyBudgetExceeded;

impl std::fmt::Display for ReplyBudgetExceeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PTY reply backlog exceeds its disk budget")
    }
}

impl std::error::Error for ReplyBudgetExceeded {}

/// Whether `error` is the spill budget's refusal of one reply, not a storage failure.
pub fn is_budget_refusal(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<ReplyBudgetExceeded>())
}

/// A snapshot of one pane's reply backlog counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplySpoolStats {
    /// Submissions refused because the spill budget was full.
    pub dropped_replies: u64,
    /// Largest number of live spilled bytes (records and headers) seen.
    pub peak_live_bytes: u64,
    /// Live spilled bytes now, on disk.
    pub live_bytes: u64,
    /// Bytes the resident tier holds allocated now, in memory: its capacity, which a drain does not
    /// return, so it can exceed the records it holds. The end of a reply the input took in part is
    /// added.
    pub resident_bytes: u64,
    /// Compactions run so far.
    pub compactions: u64,
    /// Their summed duration, in microseconds.
    pub compact_us_total: u64,
    /// The longest one, in microseconds.
    pub compact_us_max: u64,
    /// The longest a send waited for the spool lock (spool-lock contention: the writer's pop,
    /// another sender or a compaction), in microseconds; 0 when no send ever found it taken.
    pub send_lock_wait_us_max: u64,
}

struct SpoolState {
    ram: VecDeque<u8>,
    spill: Option<Spill>,
    closed: Arc<AtomicBool>,
    failure: Option<Arc<io::Error>>,
    /// The disk budget this spool's file draws from.
    pool: Arc<SpillPool>,
    /// The clock compactions are timed with.
    clock: SpoolClock,
    /// The duration of a compaction this operation ran, taken by `send` to record outside the lock.
    last_compaction: Option<Duration>,
}

impl std::fmt::Debug for SpoolState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SpoolState")
            .field("ram_len", &self.ram.len())
            .field("spill", &self.spill)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Spill {
    file: File,
    read: u64,
    written: u64,
    /// The file length charged to the pool. Declared last, so the file closes before the refund.
    charge: SpillCharge,
}

pub(crate) struct ReplyReader {
    sender: PtyReplySender,
    pub(crate) wake: Receiver<()>,
    /// Sensitive replies (clipboard reads), which never enter the spool; see `pty_sensitive_reply`.
    pub(crate) sensitive: Receiver<crate::pty::SensitiveReply>,
    /// Keeps `sensitive` connected while the reader lives; handed to the PTY handle by clone.
    sensitive_tx: Sender<crate::pty::SensitiveReply>,
}

impl PtyReplySender {
    /// Admit one complete submission; oversize, storage failure, and closed-writer errors remain explicit.
    // Ordering: closed SeqCst pairs with close; dropped_replies, peak_live_bytes and
    // send_lock_wait_us_max are Relaxed diagnostic counters that publish no other data.
    pub fn send(&self, bytes: Vec<u8>) -> io::Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            // When: closed is published, reject without waiting on an in-flight storage operation.
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        // The clock is read only when the lock was already taken, so an uncontended send reads none.
        let mut state = match self.state.try_lock() {
            Some(state) => state,
            None => {
                let before = (self.clock)();
                let state = self.state.lock();
                let waited = micros((self.clock)().saturating_duration_since(before));
                self.stats.send_lock_wait_us_max.fetch_max(waited, Ordering::Relaxed);
                state
            }
        };
        let observer = self.observer.current();
        if self.write_directly(&state, &bytes) {
            // When: write_directly took the reply, no thread needs to wake for it.
            let result = state.finish_operation(Ok(()));
            if let (Ok(()), Some(observe)) = (&result, observer) {
                observe(&bytes);
            }
            return result;
        }
        let result = state.append(&bytes);
        let result = state.finish_operation(result);
        // The spool lock fixes the order seen by every sender clone. A failed append
        // and the separate sensitive-reply channel never notify the observer.
        if let (Ok(()), Some(observe)) = (&result, observer) {
            observe(&bytes);
        }
        if result.as_ref().is_err_and(is_budget_refusal) {
            self.stats.dropped_replies.fetch_add(1, Ordering::Relaxed);
        }
        self.stats.peak_live_bytes.fetch_max(state.live_spill_bytes(), Ordering::Relaxed);
        self.stats.publish(&state);
        let compaction = state.last_compaction.take();
        drop(state);
        if let Some(took) = compaction {
            self.record_compaction(took);
        }
        // One pending hint is sufficient; notifications must not backpressure admission.
        let _ = self.wake.try_send(());
        result
    }

    /// Hand a small reply to the native input on this thread when nothing is queued ahead of it. A
    /// hand-off to the writer thread would add its wake-up to every answer a program waits for.
    // Ordering: owed_bytes Relaxed; a sampled gauge.
    fn write_directly(&self, state: &SpoolState, bytes: &[u8]) -> bool {
        const MAX_DIRECT_BYTES: usize = 4096;
        // The spool is locked, and the writer locks `direct` first, so this may only try to.
        let queued = !state.is_empty() || state.check_open().is_err();
        if bytes.is_empty() || bytes.len() > MAX_DIRECT_BYTES || queued {
            // When: queued is true, older replies go first or the writer closed, which append reports.
            return false;
        }
        let Some(mut direct) = self.direct.try_lock() else {
            // When: direct is taken, the writer is busy and will find this reply in the spool.
            return false;
        };
        let written = direct.write(bytes);
        if direct.owes_rest() {
            // When: owes_rest holds, the input took only a part and the writer waits for more room.
            self.stats.owed_bytes.store(direct.rest.len() as u64, Ordering::Relaxed);
            let _ = self.wake.try_send(());
        }
        written
    }

    /// The backlog counters as of the last send or pop. Read without the spool lock, so a sampler
    /// on the event loop never waits on a send or pop blocked in file I/O.
    // Ordering: dropped_replies, peak_live_bytes, live_bytes, resident_bytes, owed_bytes, compactions,
    // compact_us_total, compact_us_max, send_lock_wait_us_max Relaxed gauges.
    pub fn stats(&self) -> ReplySpoolStats {
        ReplySpoolStats {
            dropped_replies: self.stats.dropped_replies.load(Ordering::Relaxed),
            peak_live_bytes: self.stats.peak_live_bytes.load(Ordering::Relaxed),
            live_bytes: self.stats.live_bytes.load(Ordering::Relaxed),
            resident_bytes: self.stats.resident_bytes.load(Ordering::Relaxed)
                + self.stats.owed_bytes.load(Ordering::Relaxed),
            compactions: self.stats.compactions.load(Ordering::Relaxed),
            compact_us_total: self.stats.compact_us_total.load(Ordering::Relaxed),
            compact_us_max: self.stats.compact_us_max.load(Ordering::Relaxed),
            send_lock_wait_us_max: self.stats.send_lock_wait_us_max.load(Ordering::Relaxed),
        }
    }

    /// Count one compaction that took `took`, after the spool lock was released, and warn once per
    /// pane when it passed [`SLOW_COMPACTION`]; returns whether this call warned.
    // Ordering: compactions, compact_us_total, compact_us_max Relaxed statistics; warned_slow_compaction
    // AcqRel swap, so exactly one sender warns.
    fn record_compaction(&self, took: Duration) -> bool {
        let took_us = micros(took);
        self.stats.compactions.fetch_add(1, Ordering::Relaxed);
        self.stats.compact_us_total.fetch_add(took_us, Ordering::Relaxed);
        self.stats.compact_us_max.fetch_max(took_us, Ordering::Relaxed);
        let warn = took > SLOW_COMPACTION
            && !self.stats.warned_slow_compaction.swap(true, Ordering::AcqRel);
        if warn {
            // This compaction passed SLOW_COMPACTION and the pane had not warned before.
            tracing::warn!(
                target: "sonicterm::pty",
                compact_ms = took.as_millis() as u64,
                "PTY reply spill compaction was slow; later ones are counted, not logged"
            );
        }
        warn
    }

    /// Cancel admission without locks or file I/O; the native writer owns final storage cleanup.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.wake.try_send(());
    }
}

impl Spill {
    /// Move the live bytes to the start of the file once the consumed prefix is at least
    /// [`COMPACT_MIN_BYTES`] and at least half the file. Each live byte is copied at most once per
    /// halving, so the cost is amortised constant per admitted byte, and the file stays below
    /// twice [`SPILL_BUDGET_BYTES`] plus one record. One compaction copies at most the live bytes,
    /// under the budget, while the spool lock is held, so the writer's next `pop` can wait for it.
    fn compact_if_due(&mut self, clock: &SpoolClock) -> io::Result<Option<Duration>> {
        if self.read < COMPACT_MIN_BYTES || self.read * 2 < self.written {
            // When: `self.read` is under COMPACT_MIN_BYTES or under half of `self.written`, compaction is not due.
            return Ok(None);
        }
        self.compact(clock).map(Some)
    }

    /// Move the live bytes to the start of the file and truncate it, refunding the removed prefix
    /// to the pool only once the truncation succeeded. Under pool pressure this runs with a prefix
    /// of at least 1 MiB that may be under half the file, so it copies up to the live backlog
    /// (16 MiB) to free 1 MiB: at most 16 bytes copied per byte consumed.
    fn compact(&mut self, clock: &SpoolClock) -> io::Result<Duration> {
        let started = clock();
        let live = self.written - self.read;
        let mut buffer = vec![0; COMPACT_CHUNK_BYTES];
        let mut moved = 0;
        while moved < live {
            let step = (live - moved).min(COMPACT_CHUNK_BYTES as u64) as usize;
            // Source and destination never overlap ahead of the copy: the destination trails.
            self.file.seek(SeekFrom::Start(self.read + moved))?;
            self.file.read_exact(&mut buffer[..step])?;
            self.file.seek(SeekFrom::Start(moved))?;
            self.file.write_all(&buffer[..step])?;
            moved += step as u64;
        }
        self.file.set_len(live)?;
        self.read = 0;
        self.written = live;
        self.charge.shrink_to(live);
        Ok(clock().saturating_duration_since(started))
    }
}

impl SpoolState {
    /// Whether no reply waits and none failed.
    fn is_empty(&self) -> bool {
        self.ram.is_empty() && self.spill.is_none() && self.failure.is_none()
    }

    fn check_open(&self) -> io::Result<()> {
        if let Some(error) = &self.failure {
            // When: failure is latched, preserve its cause for subsequent admissions and reads.
            return Err(io::Error::new(error.kind(), error.clone()));
        }
        if self.closed.load(Ordering::SeqCst) {
            // When: closed is published, retained senders cannot resurrect storage.
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        Ok(())
    }

    /// Unconsumed spilled bytes, records and headers.
    fn live_spill_bytes(&self) -> u64 {
        self.spill.as_ref().map_or(0, |spill| spill.written - spill.read)
    }

    fn clear(&mut self) {
        self.ram = VecDeque::new();
        self.spill = None;
    }

    fn finish_operation<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if self.closed.load(Ordering::SeqCst) {
            // When: closed is set during file I/O, release storage without blocking the thread that requested closure.
            self.clear();
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        result
    }

    fn fail(&mut self, error: io::Error) -> io::Error {
        self.failure.get_or_insert_with(|| Arc::new(error));
        self.clear();
        self.check_open().expect_err("reply spool failure was latched")
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.append_with(bytes, |file, bytes| file.write_all(bytes))
    }

    fn append_with(
        &mut self,
        bytes: &[u8],
        write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        self.check_open()?;
        if bytes.len() > CHUNK_BYTES {
            // When: bytes exceeds one writer turn, reject rather than split a protocol submission around UI input.
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PTY reply submission exceeds 32 KiB",
            ));
        }
        if bytes.is_empty() {
            // When: bytes is empty, no record or storage is needed.
            return Ok(());
        }
        let header = (bytes.len() as u32).to_le_bytes();
        let record_len = HEADER_BYTES + bytes.len();
        if self.spill.is_none() && record_len <= RAM_BYTES - self.ram.len() {
            // When: record_len fits before any spill, keep payload and framing in the fixed resident byte FIFO.
            if self.ram.capacity() == 0 {
                self.ram = VecDeque::with_capacity(RAM_BYTES);
            }
            self.ram.extend(header);
            self.ram.extend(bytes);
            return Ok(());
        }
        if self.live_spill_bytes() + record_len as u64 > SPILL_BUDGET_BYTES {
            // When: the record would take the live spill past SPILL_BUDGET_BYTES, refuse it alone;
            // nothing is written, so the spool stays usable and older records keep their order.
            return Err(io::Error::new(io::ErrorKind::QuotaExceeded, ReplyBudgetExceeded));
        }
        let pool = Arc::clone(&self.pool);
        let clock = Arc::clone(&self.clock);
        let mut compaction = None;
        let result = (|| {
            if self.spill.is_none() {
                // Allocate a private anonymous file only after resident capacity is exhausted; its
                // charge starts empty, so a failed creation leaves nothing to refund.
                let file = tempfile::tempfile()?;
                self.spill =
                    Some(Spill { file, read: 0, written: 0, charge: SpillCharge::new(pool) });
            }
            let spill = self.spill.as_mut().expect("spill was initialized");
            compaction = spill.compact_if_due(&clock)?;
            if !spill.charge.grow(record_len as u64) {
                // When: the shared pool cannot `grow` this file by the record, a large consumed
                // prefix is compacted away first; a small one is never worth a full copy.
                if spill.read < (record_len as u64).max(COMPACT_MIN_BYTES) {
                    // When: `spill.read` is under the record and COMPACT_MIN_BYTES, refuse at once.
                    return Ok(false);
                }
                compaction = Some(spill.compact(&clock)?);
                if !spill.charge.grow(record_len as u64) {
                    // When: compaction freed too little for the pool to `grow` it, refuse the record.
                    return Ok(false);
                }
            }
            let end = spill
                .written
                .checked_add(record_len as u64)
                .ok_or_else(|| io::Error::other("PTY reply spill offset overflow"))?;
            spill.file.seek(SeekFrom::Start(spill.written))?;
            spill.file.write_all(&header)?;
            write(&mut spill.file, bytes)?;
            // Only complete records become visible; partial writes latch failure and remove the file.
            spill.written = end;
            Ok(true)
        })();
        self.last_compaction = compaction;
        match result {
            Ok(true) => Ok(()),
            Ok(false) => {
                // A spill created for this record and still empty is dropped, refunding nothing.
                if self.spill.as_ref().is_some_and(|spill| spill.written == 0) {
                    self.spill = None;
                }
                Err(io::Error::new(io::ErrorKind::QuotaExceeded, ReplyBudgetExceeded))
            }
            Err(error) => Err(self.fail(error)),
        }
    }

    fn pop(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.check_open()?;
        if !self.ram.is_empty() {
            // When: ram contains older complete records, preserve that prefix ahead of spilled records.
            let mut output = Vec::new();
            while !self.ram.is_empty() {
                let header = std::array::from_fn(|index| self.ram[index]);
                let len = u32::from_le_bytes(header) as usize;
                if output.len() + len > CHUNK_BYTES {
                    // When: output plus len exceeds CHUNK_BYTES, preserve the complete record for the next turn.
                    break;
                }
                self.ram.drain(..HEADER_BYTES);
                output.extend(self.ram.drain(..len));
            }
            return Ok(Some(output));
        }
        let Some(spill) = self.spill.as_mut() else {
            // When: spill is absent, both storage tiers are empty.
            return Ok(None);
        };
        // Read a bounded encoded window, then emit only whole records fitting one writer turn.
        let count = (spill.written - spill.read).min((CHUNK_BYTES + HEADER_BYTES) as u64) as usize;
        let mut encoded = vec![0; count];
        let result = spill
            .file
            .seek(SeekFrom::Start(spill.read))
            .and_then(|_| spill.file.read_exact(&mut encoded));
        if let Err(error) = result {
            // When: result contains a read error, no partial record can escape into the terminal stream.
            return Err(self.fail(error));
        }
        let mut output = Vec::new();
        let mut consumed = 0;
        while encoded.len() - consumed >= HEADER_BYTES {
            let header = encoded[consumed..consumed + HEADER_BYTES].try_into().unwrap();
            let len = u32::from_le_bytes(header) as usize;
            if len == 0 || len > CHUNK_BYTES {
                // When: len is zero or exceeds CHUNK_BYTES, refuse corrupt framing before allocating payload storage.
                return Err(self
                    .fail(io::Error::new(io::ErrorKind::InvalidData, "invalid PTY reply record")));
            }
            if consumed + HEADER_BYTES + len > encoded.len() || output.len() + len > CHUNK_BYTES {
                // When: consumed plus len exceeds encoded or output capacity, reread the whole record on the next turn.
                break;
            }
            output.extend_from_slice(
                &encoded[consumed + HEADER_BYTES..consumed + HEADER_BYTES + len],
            );
            consumed += HEADER_BYTES + len;
        }
        if consumed == 0 {
            // When: consumed is zero, the committed file is truncated or corrupt rather than temporarily empty.
            return Err(self.fail(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete PTY reply record",
            )));
        }
        spill.read += consumed as u64;
        if spill.read == spill.written {
            self.spill = None;
        }
        Ok(Some(output))
    }
}

/// Create the producer and sole reader with a bounded wake hint, drawing on the process pool.
/// Unit tests draw on a private unlimited pool instead, so tests running at once never refuse
/// each other's spill; a test of the budget passes its own pool to [`reply_spool_with_pool`].
pub(crate) fn reply_spool() -> (PtyReplySender, ReplyReader) {
    #[cfg(test)]
    let pool = SpillPool::new(u64::MAX);
    #[cfg(not(test))]
    let pool = SpillPool::process_default();
    reply_spool_with_pool(pool)
}

/// [`reply_spool`] drawing on `pool` instead of the process pool, so a test sees only its own
/// spools.
pub(crate) fn reply_spool_with_pool(pool: Arc<SpillPool>) -> (PtyReplySender, ReplyReader) {
    reply_spool_with(pool, Arc::new(Instant::now))
}

/// [`reply_spool_with_pool`] timing its rare paths with `clock`, so a test can control durations.
pub(crate) fn reply_spool_with(
    pool: Arc<SpillPool>,
    clock: SpoolClock,
) -> (PtyReplySender, ReplyReader) {
    let (wake, rx) = crossbeam_channel::bounded(1);
    let closed = Arc::new(AtomicBool::new(false));
    let sender = PtyReplySender {
        observer: Arc::default(),
        state: Arc::new(Mutex::new(SpoolState {
            ram: VecDeque::new(),
            spill: None,
            closed: closed.clone(),
            failure: None,
            pool,
            clock: Arc::clone(&clock),
            last_compaction: None,
        })),
        closed,
        wake,
        stats: Arc::default(),
        clock,
        direct: Arc::default(),
    };
    let (sensitive_tx, sensitive) = crate::pty::sensitive_reply_channel();
    (sender.clone(), ReplyReader { sender, wake: rx, sensitive, sensitive_tx })
}

impl ReplyReader {
    /// Let small replies go straight to the native input through `write_now` while the writer owes
    /// nothing else a turn: `input_bytes` counts the input admitted and not yet taken. `progress`
    /// counts these replies with the writer's own messages.
    pub(crate) fn set_write_now(
        &self,
        write_now: WriteNow,
        input_bytes: Arc<AtomicUsize>,
        progress: Arc<crate::pty::PtyWriterProgress>,
    ) {
        let mut direct = self.sender.direct.lock();
        direct.write_now = Some(write_now);
        direct.waiting = Some((input_bytes, self.sensitive.clone()));
        direct.progress = Some(progress);
    }

    /// Take the end of a reply that is still owed to the input, before anything else is written.
    // Ordering: owed_bytes Relaxed; the writer counts the bytes as in flight from here.
    pub(crate) fn take_rest(&self, direct: &mut DirectInput) -> Vec<u8> {
        self.sender.stats.owed_bytes.store(0, Ordering::Relaxed);
        std::mem::take(&mut direct.rest)
    }

    /// Give up the native input and whatever was still owed to it.
    fn release_input(&self) {
        let mut direct = self.sender.direct.lock();
        self.take_rest(&mut direct);
        *direct = DirectInput::default();
    }

    /// Ask for another writer turn.
    pub(crate) fn wake_again(&self) {
        let _ = self.sender.wake.try_send(());
    }

    /// The native input's lock, which the writer holds while it takes and writes a message.
    pub(crate) fn direct(&self) -> Arc<Mutex<DirectInput>> {
        Arc::clone(&self.sender.direct)
    }

    /// The sender of this reader's sensitive-reply slot, for the PTY handle.
    pub(crate) fn sensitive_sender(&self) -> Sender<crate::pty::SensitiveReply> {
        self.sensitive_tx.clone()
    }

    /// Remove whole submissions fitting a 32 KiB turn, unlocking before native PTY I/O.
    pub(crate) fn pop(&self) -> io::Result<Option<Vec<u8>>> {
        let mut state = self.sender.state.lock();
        let result = state.pop();
        let result = state.finish_operation(result);
        self.sender.stats.publish(&state);
        if !state.ram.is_empty() || state.spill.is_some() {
            // When: ram or spill still holds records, retain a wake hint for the next writer turn.
            let _ = self.sender.wake.try_send(());
        }
        result
    }

    /// Latch native writer failure for future reply admissions.
    pub(crate) fn fail(&self, error: io::Error) {
        let mut state = self.sender.state.lock();
        state.fail(error);
        // The storage is gone, so a sampler reading the gauges sees zero rather than the last backlog.
        self.sender.stats.publish(&state);
    }
}

// Lifecycle: ReplyReader drops queued sensitive replies (their custody), closes admission and clears spool state.
impl Drop for ReplyReader {
    fn drop(&mut self) {
        while self.sensitive.try_recv().is_ok() {}
        self.sender.close();
        // The native input closes with its writer, not with the last sender clone.
        self.release_input();
        let mut state = self.sender.state.lock();
        state.clear();
        self.sender.stats.publish(&state);
    }
}

/// Test-only: the reader side of a spool from [`reply_spool_for_test`], draining submissions in
/// the turns the PTY writer takes, so another crate's test sees what a program would read.
#[cfg(feature = "test-support")]
pub struct ReplyDrain(ReplyReader);

#[cfg(feature = "test-support")]
impl ReplyDrain {
    /// Take writer turns until the spool is empty and return every byte they read, in order; a
    /// turn reads only whole submissions, so a submission is never split across turns.
    pub fn drain(&self) -> io::Result<Vec<u8>> {
        let mut drained = Vec::new();
        while let Some(turn) = self.0.pop()? {
            drained.extend(turn);
        }
        Ok(drained)
    }
}

/// Test-only: a pane's real reply spool drawing on a private pool of `spill_budget_bytes`, so a
/// test applies spool pressure without the process pool, and the drain a writer would read.
#[cfg(feature = "test-support")]
pub fn reply_spool_for_test(spill_budget_bytes: u64) -> (PtyReplySender, ReplyDrain) {
    let (sender, reader) = reply_spool_with_pool(SpillPool::new(spill_budget_bytes));
    (sender, ReplyDrain(reader))
}

#[cfg(test)]
#[path = "reply_spool_tests.rs"]
mod reply_spool_tests;

#[cfg(test)]
#[path = "reply_spool_direct_tests.rs"]
mod reply_spool_direct_tests;

#[cfg(test)]
#[path = "reply_spool_pool_tests.rs"]
mod reply_spool_pool_tests;

#[cfg(test)]
#[path = "reply_spool_timing_tests.rs"]
mod reply_spool_timing_tests;
