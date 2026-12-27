//! The Unix master descriptor's reader and writer, which share one nonblocking open file.
//!
//! macOS returns at most 1 KiB from a PTY read and wakes a blocked reader for each. Under a flood
//! that wake costs more than the copy, and every small read would take the parser's lock on its
//! own. The reader therefore keeps reading while full reads keep coming and hands on one larger
//! chunk. A short read means the program paused, so it is handed on at once: a key's echo and a
//! query's answer never wait.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::Instant;

use super::pty_reader::ArrivalTime;

/// A read of at least this many bytes was probably cut by the kernel, not by the program.
const FULL_READ_BYTES: usize = 1024;
/// Most bytes in one chunk, which bounds how long parsing it holds the parser's lock.
const MAX_GATHER_BYTES: usize = 64 * 1024;
/// Empty reads in a row before a partly filled chunk is handed on. A writer blocked on the PTY's
/// buffer refills it within a few; one that paused costs only microseconds.
const MAX_EMPTY_READS: usize = 48;

/// Wait until `descriptor` reports one of `events`, a hangup or an error, and return what it reported.
fn wait_for(descriptor: &impl AsRawFd, events: libc::c_short) -> io::Result<libc::c_short> {
    let mut entry = libc::pollfd { fd: descriptor.as_raw_fd(), events, revents: 0 };
    loop {
        let ready =
            // SAFETY: `entry` is one live `pollfd` whose descriptor the caller's borrow keeps open.
            unsafe { libc::poll(&raw mut entry, 1, -1) };
        if ready >= 0 {
            // When: ready is not negative, an event, a hangup or an error is there to be read.
            return Ok(entry.revents);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            // When: error is not a signal, waiting again would only meet it again.
            return Err(error);
        }
    }
}

/// Duplicate the master's descriptor and make its open file nonblocking.
pub(super) fn nonblocking_duplicate(master: &dyn portable_pty::MasterPty) -> io::Result<File> {
    let raw = master.as_raw_fd().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "unix pty master exposed no descriptor to duplicate",
        )
    })?;
    let borrowed = {
        // SAFETY: `raw` is owned and kept open by `master`, borrowed for this whole call, and only
        // duplicated here, never closed.
        unsafe { BorrowedFd::borrow_raw(raw) }
    };
    let copy: OwnedFd = borrowed.try_clone_to_owned()?;
    let flags =
        // SAFETY: `F_GETFL` reads the status flags of a descriptor this function owns.
        unsafe { libc::fcntl(copy.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        // When: flags is negative, F_GETFL failed and there is nothing to add O_NONBLOCK to.
        return Err(io::Error::last_os_error());
    }
    let status =
        // SAFETY: `F_SETFL` changes only the status flags of a descriptor this function owns.
        unsafe { libc::fcntl(copy.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if status < 0 {
        // When: status is negative, the descriptor would still block, which its users cannot handle.
        return Err(io::Error::last_os_error());
    }
    Ok(File::from(copy))
}

/// Reads the master, gathering a flood into larger chunks.
pub(super) struct GatherReader<Source> {
    source: Source,
    /// When the newest byte of the last chunk was read. Gathering goes on after that, and a key
    /// pressed meanwhile must not look older than output the program had already printed.
    arrival: Option<ArrivalTime>,
}

impl GatherReader<File> {
    /// A reader over a duplicate of `master` that keeps `arrival`, if any, up to date.
    pub(super) fn of(
        master: &dyn portable_pty::MasterPty,
        arrival: Option<ArrivalTime>,
    ) -> io::Result<Self> {
        Ok(Self { source: nonblocking_duplicate(master)?, arrival })
    }
}

impl<Source: Read + AsRawFd> Read for GatherReader<Source> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = buf.len().min(MAX_GATHER_BYTES);
        let mut filled = 0;
        let mut empty_reads = 0;
        while filled < limit {
            match self.source.read(&mut buf[filled..limit]) {
                Ok(0) => {
                    // When: the read found the end of input, the next one reports it again.
                    break;
                }
                Ok(count) => {
                    // When: count is positive, the stream is live, so its gaps are counted afresh.
                    if let Some(arrival) = &self.arrival {
                        *arrival.lock() = Some(Instant::now());
                    }
                    filled += count;
                    empty_reads = 0;
                    if count < FULL_READ_BYTES {
                        // When: count is below FULL_READ_BYTES, the program paused; hand it on now.
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // When: error is WouldBlock, nothing is ready; only an empty chunk may sleep.
                    if filled == 0 {
                        // When: filled is zero, no byte is held back, so sleep until one arrives.
                        wait_for(&self.source, libc::POLLIN)?;
                        continue;
                    }
                    empty_reads += 1;
                    if empty_reads > MAX_EMPTY_READS {
                        // When: empty_reads passes MAX_EMPTY_READS, the stream is quiet.
                        break;
                    }
                    std::hint::spin_loop();
                }
                Err(_) if filled > 0 => {
                    // When: filled holds bytes, they go first and the next read reports the error.
                    break;
                }
                Err(error) if error.raw_os_error() == Some(libc::EIO) => {
                    // When: raw_os_error is EIO, every descriptor of the child's side closed.
                    return Ok(0);
                }
                Err(error) => {
                    // When: error is any other, a signal included, the reader thread decides.
                    return Err(error);
                }
            }
        }
        Ok(filled)
    }
}

/// Writes the master, waiting for room as a blocking descriptor would. Closing it writes nothing.
pub(super) struct WaitingWriter(Arc<File>);

impl WaitingWriter {
    /// A writer over a duplicate of `master`.
    pub(super) fn of(master: &dyn portable_pty::MasterPty) -> io::Result<Self> {
        Ok(Self(Arc::new(nonblocking_duplicate(master)?)))
    }

    /// Writes through the same descriptor that take what the terminal has room for and never wait.
    pub(super) fn write_now(&self) -> crate::reply_spool::WriteNow {
        let file = Arc::clone(&self.0);
        Box::new(move |bytes| match (&*file).write(bytes) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(0),
            result => result,
        })
    }
}

impl Write for WaitingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut hung_up = false;
        loop {
            match (&*self.0).write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // When: error is WouldBlock, the terminal is full; room or a hangup ends the wait.
                    if hung_up {
                        // When: hung_up is set and there is still no room, no one is left to make any.
                        return Err(io::Error::from_raw_os_error(libc::EIO));
                    }
                    let reported = wait_for(&*self.0, libc::POLLOUT)?;
                    hung_up = reported & libc::POLLOUT == 0;
                }
                result => {
                    // When: result is a count or any other error, write_all owns what follows.
                    return result;
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
#[path = "pty_gather_tests.rs"]
mod pty_gather_tests;
