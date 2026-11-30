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
    env_snapshot: &[(OsString, OsString)],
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
    let envp = environment(env_snapshot, builder)?;
    // Built before the fork: the child only reads these pointer arrays.
    let argv_ptrs = pointers(&argv);
    let envp_ptrs = pointers(&envp);
    // The highest descriptor number this process can hold, read now so the child need not ask.
    let limit = descriptor_limit();
    let mut command = std::process::Command::new(program);
    command
        .current_dir(cwd)
        .env_clear()
        .stdin(terminal.try_clone()?)
        .stdout(terminal.try_clone()?)
        .stderr(terminal);
    // SAFETY: the closure runs in the forked child before exec and calls only async-signal-safe
    // functions (signal, sigprocmask, setsid, ioctl, close_range, fcntl, close, execve) on memory
    // built before the fork; it allocates nothing.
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
            // Every descriptor but the terminal on 0-2 goes, whenever it was opened, so the
            // program inherits nothing the app holds; std's exec-error pipe is close-on-exec and
            // stays to report a failure. No listing, so nothing can be missed.
            close_from_three(limit);
            // Returns only on failure, which std reports to the parent as the spawn error.
            libc::execve(argv_ptrs.first(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr());
            Err(io::Error::last_os_error())
        });
    }
    #[cfg(test)]
    BEFORE_FORK.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
    Ok(Box::new(command.spawn()?))
}

/// One past the highest descriptor number this process can hold: its open-files limit, and on
/// macOS no more than the kernel's per-process maximum, which caps the table whatever the limit.
fn descriptor_limit() -> libc::c_int {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let read =
        // SAFETY: `getrlimit` writes only `limit`.
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
    let mut highest = if read == 0 { limit.rlim_cur } else { libc::rlim_t::MAX };
    #[cfg(target_os = "macos")]
    {
        let mut per_process: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let asked =
            // SAFETY: `sysctlbyname` writes at most `size` bytes into `per_process`.
            unsafe {
                libc::sysctlbyname(
                    c"kern.maxfilesperproc".as_ptr(),
                    (&raw mut per_process).cast(),
                    &raw mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
        // The kernel's per-process maximum, when read, caps the table whatever the limit says.
        if asked == 0 && per_process > 0 {
            highest = highest.min(libc::rlim_t::try_from(per_process).unwrap_or(highest));
        }
    }
    libc::c_int::try_from(highest).unwrap_or(libc::c_int::MAX)
}

/// In the forked child: close every descriptor from 3 up that lacks close-on-exec, so none is
/// inherited; those with close-on-exec, std's exec-error pipe among them, close at `execve`.
/// Uses only async-signal-safe calls and allocates nothing.
fn close_from_three(limit: libc::c_int) {
    #[cfg(target_os = "linux")]
    {
        // One call marks every descriptor from 3 close-on-exec, on Linux 5.11 and later.
        let marked =
            // SAFETY: `close_range` only changes this child's own descriptor flags.
            unsafe { libc::close_range(3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as _) };
        if marked == 0 {
            // When: `marked == 0`, `close_range` succeeded and every descriptor from 3 closes at
            // `execve`.
            return;
        }
    }
    for fd in 3..limit {
        let flags =
            // SAFETY: `fcntl(F_GETFD)` only reads `fd`'s flags; an unused `fd` gives -1.
            unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags != -1 && flags & libc::FD_CLOEXEC == 0 {
            // When: `flags` lack FD_CLOEXEC, the program would inherit `fd`, so it closes.
            // SAFETY: `fd` is open in this child, which owns its copy; closing it touches
            // nothing in the parent.
            unsafe {
                libc::close(fd);
            }
        }
    }
}

/// `KEY=VALUE` entries for the program, byte for byte as `builder` holds them: the environment
/// snapshot the builder was seeded with, `env_snapshot`, with the launch's changes, and `SHELL` as
/// portable-pty sets it for a spawn. A key or value that is not UTF-8 is kept as it is.
fn environment(
    env_snapshot: &[(OsString, OsString)],
    builder: &CommandBuilder,
) -> io::Result<Vec<CString>> {
    // Every key the builder may hold: the snapshot it was seeded with, and those the launch set
    // since (UTF-8, as the launch's own variables are). Values come from the builder.
    let mut keys: Vec<OsString> = env_snapshot.iter().map(|(key, _)| key.clone()).collect();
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
