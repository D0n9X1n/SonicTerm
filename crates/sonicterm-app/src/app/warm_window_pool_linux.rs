//! PSI reports priority readiness, not a readable byte stream. A private epoll set
//! filters out ordinary reads and lends its readiness to the existing async-io reactor.

use super::PressureMailbox;
use async_io::Async;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

struct Notify {
    pending: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Wake for Notify {
    fn wake(self: Arc<Self>) {
        self.pending.store(true, Ordering::SeqCst);
        (self.wake)();
    }
}

pub(super) struct PressureSource {
    ready: Async<OwnedFd>,
    // Closing either descriptor unregisters its trigger. Never share a file description
    // between triggers: the kernel accepts just one pressure threshold per open.
    _triggers: [File; 2],
    notify: Arc<Notify>,
}

fn trigger(spec: &[u8]) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/proc/pressure/memory")?;
    if file.write(spec)? != spec.len() {
        // When: write accepts only part of spec, a second write cannot complete a PSI command.
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(file)
}

impl PressureSource {
    pub(super) fn new(
        _mailbox: Arc<PressureMailbox>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        // A two-second window works without a privileged short-window trigger. Some tasks
        // stalled for 10% signals warning; all tasks stalled for 5% signals critical.
        let triggers =
            [trigger(b"some 200000 2000000\0").ok()?, trigger(b"full 100000 2000000\0").ok()?];
        Self::watch(triggers, libc::EPOLLPRI, wake).ok()
    }

    pub(super) fn watch(
        triggers: [File; 2],
        interest: i32,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let raw =
            // SAFETY: epoll_create1 has no pointer arguments and returns a fresh descriptor or -1.
            unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if raw < 0 {
            // When: raw is negative, no descriptor exists to close.
            return Err(io::Error::last_os_error());
        }
        let poller =
            // SAFETY: raw is a fresh successful epoll_create1 result, transferred exactly once.
            unsafe { OwnedFd::from_raw_fd(raw) };
        for (file, mask) in triggers.iter().zip([2, 4]) {
            let mut event = libc::epoll_event { events: interest as u32, u64: mask };
            let result =
                // SAFETY: Both descriptors are live and epoll_ctl copies the initialized event during this call.
                unsafe {
                libc::epoll_ctl(
                    poller.as_raw_fd(),
                    libc::EPOLL_CTL_ADD,
                    file.as_raw_fd(),
                    &mut event,
                )
            };
            if result < 0 {
                // When: result rejects either trigger, drop the entire registration.
                return Err(io::Error::last_os_error());
            }
        }
        let source = Self {
            ready: Async::new_nonblocking(poller)?,
            _triggers: triggers,
            notify: Arc::new(Notify { pending: AtomicBool::new(false), wake: Box::new(wake) }),
        };
        source.arm()?;
        Ok(source)
    }

    fn arm(&self) -> io::Result<()> {
        let waker = Waker::from(Arc::clone(&self.notify));
        let mut context = Context::from_waker(&waker);
        // Consume the prior readiness tick, then register for the next one.
        if let Poll::Ready(result) = self.ready.poll_readable(&mut context) {
            result?;
            if let Poll::Ready(result) = self.ready.poll_readable(&mut context) {
                result?;
                self.notify.clone().wake();
            }
        }
        Ok(())
    }

    /// Only a reactor wake can reach epoll_wait. Never wait on the event-loop thread.
    pub(super) fn drain(&self, mailbox: &PressureMailbox) -> io::Result<()> {
        if !self.notify.pending.swap(false, Ordering::SeqCst) {
            // When: pending is clear, maintenance has no kernel work to do.
            return Ok(());
        }
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; 2];
        let count =
            // SAFETY: The live epoll descriptor receives at most two events in the two-element output array.
            unsafe { libc::epoll_wait(self.ready.as_raw_fd(), events.as_mut_ptr(), 2, 0) };
        if count < 0 {
            // When: count is negative, interrupted waits can rearm; other errors retire the source.
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                // When: error is not Interrupted, another wake cannot repair the descriptor.
                return Err(error);
            }
            return self.arm();
        }
        for event in &events[..count as usize] {
            if event.events & (libc::EPOLLERR | libc::EPOLLHUP) as u32 != 0 {
                // When: EPOLLERR or EPOLLHUP persists, rearming would spin the reactor.
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            // PSI is a pulse, not a level with a normal callback. Start the normal
            // cooldown in the same batch; the app is already awake on this turn.
            mailbox.publish(event.u64 as usize | 1);
        }
        self.arm()
    }
}
