//! Unix: start a launcher's resolved program on a PTY by `execve` alone.
//!
//! `std::process::Command` (which `portable-pty` uses) runs a program through `execvp`, and libc
//! retries a file the kernel refuses with `ENOEXEC` through `/bin/sh`. A direct launch promises
//! never to run a shell, so the child here calls `execve` itself from `pre_exec`: success replaces
//! the child before std's own exec runs, and a failure is returned as the spawn error.

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;

use portable_pty::{Child, CommandBuilder, MasterPty};

/// Run `program` with `args` (argv[0] is `program` as resolved), the environment `builder` holds
/// and working folder `cwd`, as the session leader of the PTY whose master is `master`. Returns the
/// child, or the `execve` error without having run anything else.
pub(super) fn spawn_direct(
    master: &dyn MasterPty,
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env_keys: &[OsString],
    builder: &CommandBuilder,
) -> anyhow::Result<Box<dyn Child + Send + Sync>> {
    #[cfg(test)]
    AT_START.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
    let tty = master.tty_name().ok_or_else(|| anyhow::anyhow!("the PTY has no terminal name"))?;
    // `O_NOCTTY`: opening the slave must never make it the app's own controlling terminal,
    // which would leave the child's `TIOCSCTTY` refused.
    let terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(&tty)?;
    let c_program = c_string(program.as_os_str())?;
    let mut argv = vec![c_program.clone()];
    for arg in args {
        argv.push(c_string(arg)?);
    }
    let envp = environment(env_keys, builder)?;
    // Built before the fork: the child only reads these pointer arrays.
    let argv_ptrs = pointers(&argv);
    let envp_ptrs = pointers(&envp);
    // The child lists its own descriptors after the fork into this, allocated now; a descriptor
    // another thread opens up to the fork is in that listing.
    let mut listing = DescriptorListing::new();
    let mut command = std::process::Command::new(program);
    command
        .current_dir(cwd)
        .env_clear()
        .stdin(terminal.try_clone()?)
        .stdout(terminal.try_clone()?)
        .stderr(terminal);
    // SAFETY: the closure runs in the forked child before exec and calls only async-signal-safe
    // functions (signal, sigprocmask, setsid, ioctl, proc_pidinfo or open/getdents64, fcntl, close,
    // execve) on memory built before the
    // fork; it allocates nothing.
    unsafe {
        command.pre_exec(move || {
            for signal in [
                libc::SIGCHLD,
                libc::SIGHUP,
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGTERM,
                libc::SIGALRM,
            ] {
                libc::signal(signal, libc::SIG_DFL);
            }
            let empty: libc::sigset_t = std::mem::zeroed();
            libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
            if libc::setsid() == -1 {
                // When: `setsid` fails, the child cannot lead a session, so it stops here.
                return Err(io::Error::last_os_error());
            }
            #[allow(clippy::cast_lossless)]
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                // When: `TIOCSCTTY` fails, the PTY cannot be the controlling terminal.
                return Err(io::Error::last_os_error());
            }
            // Every descriptor but the terminal on 0-2 closes, as portable-pty's own spawn does,
            // except std's exec-error pipe, which is close-on-exec and reports a failure; the
            // program inherits nothing the app holds. `close` is async-signal-safe.
            if !listing.close_inheritable() {
                // When: `close_inheritable` could not list the child's descriptors, the program
                // is not started rather than risk one it should not hold.
                return Err(io::Error::other("cannot list the descriptors to close"));
            }
            // Returns only on failure, which std reports to the parent as the spawn error.
            libc::execve(argv_ptrs.first(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr());
            Err(io::Error::last_os_error())
        });
    }
    #[cfg(test)]
    BEFORE_FORK.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
    Ok(Box::new(command.spawn()?))
}

/// Room to list the child's open descriptors after the fork, where it may not allocate.
struct DescriptorListing {
    buffer: Vec<u8>,
}

impl DescriptorListing {
    /// Room for every descriptor this process may open, up to a bound that a listing larger than
    /// it reports by refusing.
    fn new() -> Self {
        let limit =
            // SAFETY: `sysconf` only reads a process limit.
            unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        let count = usize::try_from(limit).unwrap_or(4096).clamp(256, 1 << 20);
        Self { buffer: vec![0; count * ENTRY_BYTES] }
    }

    /// In the forked child: close every descriptor above 2 that lacks close-on-exec. Returns
    /// whether the listing was complete. Uses only async-signal-safe calls on the buffer.
    fn close_inheritable(&mut self) -> bool {
        let Some(count) = list_descriptors(&mut self.buffer) else {
            // When: `list_descriptors` failed or overflowed, the listing is incomplete.
            return false;
        };
        for index in 0..count {
            let fd = descriptor_at(&self.buffer, index);
            if fd <= 2 {
                // When: `fd` is the terminal on 0-2, the program keeps it.
                continue;
            }
            let flags =
                // SAFETY: `fcntl(F_GETFD)` only reads `fd`'s flags; a closed `fd` gives -1.
                unsafe { libc::fcntl(fd, libc::F_GETFD) };
            // Only a descriptor open without close-on-exec would reach the program; std's own
            // exec-error pipe is close-on-exec and stays to report a failure.
            if flags != -1 && flags & libc::FD_CLOEXEC == 0 {
                // When: `flags` lack FD_CLOEXEC, the program would inherit `fd`, so it closes.
                // SAFETY: `fd` is open in this child, which owns its copy; closing it touches
                // nothing in the parent.
                unsafe {
                    libc::close(fd);
                }
            }
        }
        true
    }
}

/// macOS: `proc_pidinfo(PROC_PIDLISTFDS)` fills `proc_fdinfo` records.
#[cfg(target_os = "macos")]
const ENTRY_BYTES: usize = std::mem::size_of::<libc::proc_fdinfo>();

/// macOS: list this process's descriptors into `buffer`; the number listed, or `None`.
#[cfg(target_os = "macos")]
fn list_descriptors(buffer: &mut [u8]) -> Option<usize> {
    let size = libc::c_int::try_from(buffer.len()).ok()?;
    let filled =
        // SAFETY: `proc_pidinfo` writes at most `size` bytes into `buffer`, which holds them.
        unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                buffer.as_mut_ptr().cast(),
                size,
            )
        };
    let filled = usize::try_from(filled).ok().filter(|filled| *filled > 0)?;
    // A full buffer may have been cut short; refuse rather than miss one.
    (filled < buffer.len()).then_some(filled / ENTRY_BYTES)
}

/// macOS: the descriptor number of record `index`.
#[cfg(target_os = "macos")]
fn descriptor_at(buffer: &[u8], index: usize) -> libc::c_int {
    let start = index * ENTRY_BYTES;
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&buffer[start..start + 4]);
    libc::c_int::from_ne_bytes(bytes)
}

/// Linux and other Unix: one descriptor number per 4 bytes, read from `/proc/self/fd` or
/// `/dev/fd` with `getdents64`.
#[cfg(not(target_os = "macos"))]
const ENTRY_BYTES: usize = 4;

/// Linux and other Unix: list this process's descriptors as numbers at the front of `buffer`,
/// reading directory records into its back half; the number listed, or `None`.
#[cfg(not(target_os = "macos"))]
fn list_descriptors(buffer: &mut [u8]) -> Option<usize> {
    #[cfg(target_os = "linux")]
    let path = c"/proc/self/fd";
    #[cfg(not(target_os = "linux"))]
    let path = c"/dev/fd";
    let dir =
        // SAFETY: `path` is a NUL-terminated literal; `open` only reads it.
        unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if dir < 0 {
        // When: `dir < 0`, the listing could not be opened and is incomplete.
        return None;
    }
    let half = buffer.len() / 2;
    let (numbers, records) = buffer.split_at_mut(half);
    let mut count = 0;
    let complete = loop {
        let read =
            // SAFETY: `getdents64` writes at most `records.len()` bytes into `records`.
            unsafe { libc::syscall(libc::SYS_getdents64, dir, records.as_mut_ptr(), records.len()) };
        if read <= 0 {
            // When: `read <= 0`, `getdents64` reached the end (0) or failed (< 0).
            break read == 0;
        }
        let mut offset = 0;
        let read = usize::try_from(read).unwrap_or(0);
        while offset + 19 <= read {
            let length =
                usize::from(u16::from_ne_bytes([records[offset + 16], records[offset + 17]]));
            let name = &records[offset + 19..(offset + length).min(read)];
            let digits = name.iter().take_while(|byte| byte.is_ascii_digit()).count();
            if digits > 0 && name.get(digits) == Some(&0) {
                // When: `name` is all digits up to its NUL, it is a descriptor number.
                let mut fd: libc::c_int = 0;
                for byte in &name[..digits] {
                    fd = fd.saturating_mul(10).saturating_add(libc::c_int::from(byte - b'0'));
                }
                if (count + 1) * ENTRY_BYTES > numbers.len() {
                    // When: `numbers` is full, the listing would be cut short.
                    // SAFETY: `dir` was opened above and is closed once here.
                    unsafe {
                        libc::close(dir);
                    }
                    return None;
                }
                numbers[count * ENTRY_BYTES..(count + 1) * ENTRY_BYTES]
                    .copy_from_slice(&fd.to_ne_bytes());
                count += 1;
            }
            offset += length.max(1);
        }
    };
    // SAFETY: `dir` was opened above and is closed once here.
    unsafe {
        libc::close(dir);
    }
    complete.then_some(count)
}

/// Linux and other Unix: the descriptor number at `index`.
#[cfg(not(target_os = "macos"))]
fn descriptor_at(buffer: &[u8], index: usize) -> libc::c_int {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&buffer[index * ENTRY_BYTES..(index + 1) * ENTRY_BYTES]);
    libc::c_int::from_ne_bytes(bytes)
}

/// `KEY=VALUE` entries for the program, byte for byte as `builder` holds them: the environment
/// `CommandBuilder::new` copied, whose names are `env_keys`, with the builder's changes, and `SHELL` as
/// portable-pty sets it for a spawn. A key or value that is not UTF-8 is kept as it is.
fn environment(env_keys: &[OsString], builder: &CommandBuilder) -> io::Result<Vec<CString>> {
    // Every key the builder may hold: those of the environment it copied, read with it, and
    // those it set since (UTF-8, as the launch's own variables are).
    let mut keys: Vec<OsString> = env_keys.to_vec();
    keys.extend(builder.iter_extra_env_as_str().map(|(key, _)| OsString::from(key)));
    keys.push(OsString::from("SHELL"));
    keys.sort();
    keys.dedup();
    let mut entries = Vec::with_capacity(keys.len());
    for key in keys {
        let value = match builder.get_env(&key) {
            Some(value) => value.to_owned(),
            None if key == "SHELL" => OsString::from(builder.get_shell()),
            None => {
                // When: `get_env` finds no `key`, the builder removed it, so it is not passed on.
                continue;
            }
        };
        let mut entry = key.into_vec();
        entry.push(b'=');
        entry.extend_from_slice(value.as_bytes());
        entries
            .push(CString::new(entry).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?);
    }
    Ok(entries)
}

#[cfg(test)]
thread_local! {
    /// A test's action as a direct launch starts, after its builder copied the environment.
    pub(crate) static AT_START: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
    /// A test's action just before the fork, after everything the child uses is prepared, to
    /// open a descriptor there as another thread could.
    pub(crate) static BEFORE_FORK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A NUL-terminated copy of `text`; an interior NUL cannot name a program, argument or variable.
fn c_string(text: &OsStr) -> io::Result<CString> {
    CString::new(text.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// A null-terminated array of pointers into `strings`, which must outlive it.
fn pointers(strings: &[CString]) -> SendPointers {
    let mut pointers: Vec<*const libc::c_char> = strings.iter().map(|text| text.as_ptr()).collect();
    pointers.push(std::ptr::null());
    SendPointers(pointers)
}

/// Pointer arrays moved into the `pre_exec` closure, which std requires to be `Send + Sync`.
struct SendPointers(Vec<*const libc::c_char>);

impl SendPointers {
    /// The array itself, null-terminated.
    fn as_ptr(&self) -> *const *const libc::c_char {
        self.0.as_ptr()
    }

    /// The first string, or null for an empty array.
    fn first(&self) -> *const libc::c_char {
        self.0.first().copied().unwrap_or(std::ptr::null())
    }
}
// SAFETY: the pointers name `CString`s the spawning thread keeps alive until `spawn` returns, and
// only the forked child, a copy of that thread, reads them.
unsafe impl Send for SendPointers {}
// SAFETY: as for `Send`; nothing writes through them.
unsafe impl Sync for SendPointers {}
