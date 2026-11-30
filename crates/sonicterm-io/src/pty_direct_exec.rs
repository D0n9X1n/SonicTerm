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
    builder: &CommandBuilder,
) -> anyhow::Result<Box<dyn Child + Send + Sync>> {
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
    let envp = environment(builder)?;
    // Built before the fork: the child only reads these pointer arrays.
    let argv_ptrs = pointers(&argv);
    let envp_ptrs = pointers(&envp);
    // Listed before the fork, so the child closes exactly these, however high, without a scan.
    let inherited = open_descriptors();
    let mut command = std::process::Command::new(program);
    command
        .current_dir(cwd)
        .env_clear()
        .stdin(terminal.try_clone()?)
        .stdout(terminal.try_clone()?)
        .stderr(terminal);
    // SAFETY: the closure runs in the forked child before exec and calls only async-signal-safe
    // functions (signal, sigprocmask, setsid, ioctl, fcntl, close, execve) on memory built before the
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
            for &fd in &inherited {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                // Only a descriptor open without close-on-exec would reach the program.
                if flags != -1 && flags & libc::FD_CLOEXEC == 0 {
                    libc::close(fd);
                }
            }
            // Returns only on failure, which std reports to the parent as the spawn error.
            libc::execve(argv_ptrs.first(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr());
            Err(io::Error::last_os_error())
        });
    }
    Ok(Box::new(command.spawn()?))
}

/// Every descriptor above 2 this process has open now. A descriptor opened by another thread
/// after this list is read is not in it; the app opens its own with close-on-exec, as Rust does.
fn open_descriptors() -> Vec<libc::c_int> {
    // Linux lists them under /proc; macOS and the BSDs under /dev/fd.
    #[cfg(target_os = "linux")]
    let listing = "/proc/self/fd";
    #[cfg(not(target_os = "linux"))]
    let listing = "/dev/fd";
    let Ok(entries) = std::fs::read_dir(listing) else {
        // When: `read_dir` cannot list `listing`, nothing beyond std's own cloexec is closed.
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<libc::c_int>().ok())
        .filter(|fd| *fd > 2)
        .collect()
}

/// `KEY=VALUE` entries for the program, byte for byte as `builder` holds them: the app's own
/// environment (which `CommandBuilder::new` copied) with the builder's changes, and `SHELL` as
/// portable-pty sets it for a spawn. A key or value that is not UTF-8 is kept as it is.
fn environment(builder: &CommandBuilder) -> io::Result<Vec<CString>> {
    // Every key the builder may hold: its own listing (UTF-8 keys, including any the app's
    // environment lost since the builder copied it) and the app's environment for the rest.
    let mut keys: Vec<OsString> = std::env::vars_os().map(|(key, _)| key).collect();
    keys.extend(builder.iter_full_env_as_str().map(|(key, _)| OsString::from(key)));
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
