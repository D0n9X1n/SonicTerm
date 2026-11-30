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
    let terminal = open_terminal(master)?;
    let c_program = c_string(program.as_os_str())?;
    let mut argv = vec![c_program.clone()];
    for arg in args {
        argv.push(c_string(arg)?);
    }
    let envp = environment(env_snapshot, builder)?;
    // Built before the fork: the child only reads these pointer arrays.
    let argv_ptrs = pointers(&argv);
    let envp_ptrs = pointers(&envp);
    // Room for the child's descriptor listing and the fallback bound, made before the fork; with
    // no known kernel maximum the launch is refused rather than closing up to a guess.
    let mut room = ListingRoom::new()?;
    let mut command = std::process::Command::new(program);
    command
        .current_dir(cwd)
        .env_clear()
        .stdin(terminal.try_clone()?)
        .stdout(terminal.try_clone()?)
        .stderr(terminal);
    // SAFETY: the closure runs in the forked child before exec and calls only async-signal-safe
    // functions (signal, sigprocmask, setsid, ioctl, close_range, getpid, proc_pidinfo, open,
    // getdents, fcntl, close, execve) on memory built before the fork; it allocates nothing.
    unsafe {
        command.pre_exec(move || Err(child_setup(&mut room, &argv_ptrs, &envp_ptrs)));
    }
    #[cfg(test)]
    BEFORE_FORK.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
    Ok(Box::new(command.spawn()?))
}

/// The PTY's terminal end, opened read-write with `O_NOCTTY`, so it never becomes the app's own
/// controlling terminal, which would leave the child's `TIOCSCTTY` refused. It needs no `/proc`.
fn open_terminal(master: &dyn MasterPty) -> io::Result<std::fs::File> {
    #[cfg(target_os = "linux")]
    if let Some(peer) = master.as_raw_fd().and_then(terminal_peer) {
        // When: `terminal_peer` opened the terminal from the master, no name is needed.
        return Ok(peer);
    }
    let tty =
        terminal_name(master).ok_or_else(|| io::Error::other("the PTY has no terminal name"))?;
    std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open(tty)
}

/// Linux 4.13 and later: open the master's terminal end directly with `TIOCGPTPEER`, which
/// reads no name and needs no `/proc`; `None` where the kernel lacks it.
#[cfg(target_os = "linux")]
fn terminal_peer(master: std::os::fd::RawFd) -> Option<std::fs::File> {
    use std::os::fd::FromRawFd;
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    let peer =
        // SAFETY: `TIOCGPTPEER` on the live master takes its open flags as the argument and
        // returns a new descriptor, or -1.
        unsafe { libc::ioctl(master, libc::TIOCGPTPEER as _, flags) };
    (peer >= 0).then(|| {
        // SAFETY: a non-negative `peer` is a new descriptor this function alone owns.
        unsafe { std::fs::File::from_raw_fd(peer) }
    })
}

/// The terminal's path: on Linux from `ptsname_r` on the master, which reads no `/proc` (musl's
/// `ttyname_r`, which portable-pty's name comes from, does), else portable-pty's name.
fn terminal_name(master: &dyn MasterPty) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(name) = master.as_raw_fd().and_then(pts_name) {
        // When: `pts_name` named the terminal from the master, that name is used.
        return Some(name);
    }
    master.tty_name()
}

/// Linux: the terminal path `ptsname_r` gives for `master`.
#[cfg(target_os = "linux")]
fn pts_name(master: std::os::fd::RawFd) -> Option<std::path::PathBuf> {
    let mut name = [0 as libc::c_char; 128];
    let named =
        // SAFETY: `ptsname_r` writes at most `name.len()` bytes, NUL-terminated, into `name`.
        unsafe { libc::ptsname_r(master, name.as_mut_ptr(), name.len()) };
    if named != 0 {
        // When: `named != 0`, the master has no terminal name.
        return None;
    }
    let text =
        // SAFETY: a successful `ptsname_r` left a NUL-terminated string in `name`.
        unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    Some(std::path::PathBuf::from(OsStr::from_bytes(text.to_bytes())))
}

/// In the forked child: reset signals, lead a new session with the terminal on 0-2 as its
/// controlling terminal, close every inheritable descriptor from 3, then `execve` `argv` with
/// `envp`. Returns only on failure, with the error std reports to the parent as the spawn error.
///
/// # Safety
///
/// Call it only in a process that may lose its signal handlers, session and inheritable
/// descriptors, with `argv` and `envp` naming strings that are still alive.
// SAFETY: the caller upholds the contract above; each call inside states its own.
unsafe fn child_setup(
    room: &mut ListingRoom,
    argv: &SendPointers,
    envp: &SendPointers,
) -> io::Error {
    for signal in
        [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM]
    {
        // SAFETY: resetting a signal to its default touches only this process's handlers.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
        }
    }
    let empty: libc::sigset_t =
        // SAFETY: an all-zero `sigset_t` is the empty set.
        unsafe { std::mem::zeroed() };
    // SAFETY: `empty` is a valid set, and no old mask is asked for.
    unsafe {
        libc::sigprocmask(libc::SIG_SETMASK, &raw const empty, std::ptr::null_mut());
    }
    let led =
        // SAFETY: `setsid` only changes this process's session.
        unsafe { libc::setsid() };
    if led == -1 {
        // When: `led == -1`, `setsid` failed: the child cannot lead a session, so it stops here.
        return io::Error::last_os_error();
    }
    #[allow(clippy::cast_lossless)]
    let taken =
        // SAFETY: `TIOCSCTTY` on descriptor 0 takes no pointer.
        unsafe { libc::ioctl(0, libc::TIOCSCTTY as _, 0) };
    if taken == -1 {
        // When: `taken == -1`, `TIOCSCTTY` failed: the PTY cannot be the controlling terminal.
        return io::Error::last_os_error();
    }
    // Every descriptor but the terminal on 0-2 goes, whenever it was opened, so the program
    // inherits nothing the app holds; std's exec-error pipe is close-on-exec and stays to report
    // a failure.
    close_inheritable(room);
    // SAFETY: `argv` and `envp` are null-terminated arrays of live NUL-terminated strings.
    unsafe {
        libc::execve(argv.first(), argv.as_ptr(), envp.as_ptr());
    }
    io::Error::last_os_error()
}

/// Room, allocated before the fork, for the child to find its descriptors in.
pub(super) struct ListingRoom {
    /// Directory records for `getdents64`, or the `/dev/fd` entries on macOS.
    records: Vec<u8>,
    /// macOS: `proc_fdinfo` entries for `proc_pidinfo(PROC_PIDLISTFDS)`, sized from the
    /// descriptors open before the fork with headroom for more.
    #[cfg(target_os = "macos")]
    open: Vec<libc::proc_fdinfo>,
    /// The last-resort loop's bound: see [`fallback_bound`].
    bound: libc::c_int,
}

impl ListingRoom {
    /// Room to read one listing in pieces, the macOS descriptor list, and the fallback bound; an
    /// error when the kernel's descriptor maximum cannot be read.
    pub(super) fn new() -> io::Result<Self> {
        Self::with_records(64 * 1024)
    }

    /// Room for `bytes` of listing records at a time, the macOS descriptor list, and the
    /// fallback bound.
    fn with_records(bytes: usize) -> io::Result<Self> {
        Ok(Self {
            records: vec![0; bytes],
            #[cfg(target_os = "macos")]
            open: vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; open_count_headroom()],
            bound: fallback_bound(read_kernel_cap()?)?,
        })
    }
}

/// macOS: how many `proc_fdinfo` entries to make room for: those open now, doubled, plus 256,
/// so descriptors another thread opens before the fork still fit.
#[cfg(target_os = "macos")]
fn open_count_headroom() -> usize {
    let size =
        // SAFETY: a null buffer asks `proc_pidinfo` only for the size the list needs.
        unsafe {
            libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0)
        };
    let open = usize::try_from(size).unwrap_or(0) / std::mem::size_of::<libc::proc_fdinfo>();
    open * 2 + 256
}

/// The last-resort loop's bound, for when the child can list its descriptors no other way: the
/// kernel's per-process maximum `cap` (`kern.maxfilesperproc` on macOS, `fs.nr_open` on Linux),
/// which no descriptor can reach or pass. Never the open-files limit: a lowered one leaves
/// descriptors above it open, and macOS reports an unlimited hard limit. A maximum past `c_int`
/// is refused, not clamped.
pub(super) fn fallback_bound(cap: u64) -> io::Result<libc::c_int> {
    libc::c_int::try_from(cap).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "the kernel's descriptor maximum is too large")
    })
}

/// The kernel's descriptor maximum, or under test what [`CAP_READ`] stands in with.
fn read_kernel_cap() -> io::Result<u64> {
    #[cfg(test)]
    if let Some(stand_in) = CAP_READ.with_borrow(|stand_in| stand_in.as_ref().map(|read| read())) {
        // When: `CAP_READ` holds a `stand_in`, that test answer is the maximum.
        return stand_in;
    }
    kernel_cap()
}

/// macOS: the kernel's per-process descriptor maximum, `kern.maxfilesperproc`.
#[cfg(target_os = "macos")]
pub(super) fn kernel_cap() -> io::Result<u64> {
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
    if asked != 0 {
        // When: `asked` is not 0, `sysctlbyname` failed and the maximum is not known.
        return Err(io::Error::last_os_error());
    }
    positive_cap(u64::try_from(per_process).ok())
}

/// Linux: the kernel's per-process descriptor maximum, `fs.nr_open`, read before the fork; an
/// administrator may raise it past its 2^20 default.
#[cfg(target_os = "linux")]
pub(super) fn kernel_cap() -> io::Result<u64> {
    parse_cap(&std::fs::read_to_string("/proc/sys/fs/nr_open")?)
}

/// The descriptor maximum a sysctl file holds, `text`; an error unless it is one positive number.
#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_cap(text: &str) -> io::Result<u64> {
    positive_cap(text.trim().parse::<u64>().ok())
}

/// `cap` when it is a positive maximum, else an error.
fn positive_cap(cap: Option<u64>) -> io::Result<u64> {
    cap.filter(|cap| *cap > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no readable descriptor maximum"))
}

/// Other Unix: no known maximum, so a direct launch is refused there rather than guessed.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn kernel_cap() -> io::Result<u64> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "no known descriptor maximum"))
}

/// In the forked child: close every descriptor from 3 that lacks close-on-exec, so the program
/// inherits none, at least as main's portable-pty spawn does. std's exec-error pipe is
/// close-on-exec and stays to report a failure; the rest with close-on-exec close at `execve`.
/// Uses only async-signal-safe calls on memory allocated before the fork.
pub(super) fn close_inheritable(room: &mut ListingRoom) {
    #[cfg(target_os = "linux")]
    {
        // Linux 5.11 and later mark every descriptor from 3 close-on-exec in one call, through
        // the raw syscall, which needs no libc symbol and so builds on GNU and musl alike.
        let marked =
            // SAFETY: `close_range` only changes this child's own descriptor flags.
            unsafe {
                libc::syscall(
                    libc::SYS_close_range,
                    3 as libc::c_uint,
                    libc::c_uint::MAX,
                    CLOSE_RANGE_CLOEXEC,
                )
            };
        if marked == 0 {
            // When: `marked == 0`, every descriptor from 3 now closes at `execve`.
            return;
        }
    }
    close_without_range(room);
}

/// Without `close_range`: close what the descriptor listing names, else every descriptor up to
/// the fallback bound.
fn close_without_range(room: &mut ListingRoom) {
    #[cfg(target_os = "macos")]
    if close_open_list(&mut room.open) {
        // When: `close_open_list` read the whole descriptor list, every open one is handled.
        return;
    }
    if close_listed(LISTING, &mut room.records) {
        // When: `close_listed` read the whole listing, every listed descriptor is handled.
        return;
    }
    close_below(room.bound);
}

/// macOS: list this process's open descriptors with `proc_pidinfo(PROC_PIDLISTFDS)` into
/// `open`, and close each from 3 that lacks close-on-exec. Returns whether the whole list fit.
#[cfg(target_os = "macos")]
fn close_open_list(open: &mut [libc::proc_fdinfo]) -> bool {
    let room = std::mem::size_of_val(open);
    let Ok(room) = libc::c_int::try_from(room) else {
        // When: `room` overflows c_int, the list cannot be asked for.
        return false;
    };
    let filled =
        // SAFETY: `proc_pidinfo` writes at most `room` bytes of `proc_fdinfo` into `open`.
        unsafe {
            libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDLISTFDS, 0, open.as_mut_ptr().cast(), room)
        };
    let Ok(filled) = usize::try_from(filled) else {
        // When: `filled` is negative, the list could not be read.
        return false;
    };
    if filled == 0 || filled >= std::mem::size_of_val(open) {
        // When: nothing came back, or the list filled its room and may have been cut, it is
        // not trusted.
        return false;
    }
    let count = filled / std::mem::size_of::<libc::proc_fdinfo>();
    for entry in &open[..count] {
        if entry.proc_fd > 2 {
            close_if_inheritable(entry.proc_fd);
        }
    }
    true
}

/// Close every descriptor from 3 below `bound` that lacks close-on-exec.
fn close_below(bound: libc::c_int) {
    for fd in 3..bound {
        close_if_inheritable(fd);
    }
}

/// This process's descriptor listing.
#[cfg(target_os = "linux")]
const LISTING: &std::ffi::CStr = c"/proc/self/fd";
/// This process's descriptor listing.
#[cfg(not(target_os = "linux"))]
const LISTING: &std::ffi::CStr = c"/dev/fd";

/// `CLOSE_RANGE_CLOEXEC` from linux/close_range.h.
#[cfg(target_os = "linux")]
const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;

/// Close `fd` if it is open without close-on-exec.
fn close_if_inheritable(fd: libc::c_int) {
    let flags =
        // SAFETY: `fcntl(F_GETFD)` only reads `fd`'s flags; an unused `fd` gives -1.
        unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags != -1 && flags & libc::FD_CLOEXEC == 0 {
        // When: `flags` lack FD_CLOEXEC, the program would inherit `fd`, so it closes.
        // SAFETY: `fd` is open in this child, which owns its copy; closing it touches nothing
        // in the parent.
        unsafe {
            libc::close(fd);
        }
    }
}

/// Read the descriptor listing at `path` (this process's: [`LISTING`]) in pieces into `records`
/// and close each listed descriptor from 3 that lacks close-on-exec. Returns whether the whole
/// listing was read.
fn close_listed(path: &std::ffi::CStr, records: &mut [u8]) -> bool {
    let dir =
        // SAFETY: `path` is a NUL-terminated literal; `open` only reads it.
        unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if dir < 0 {
        // When: `dir < 0`, the listing cannot be opened.
        return false;
    }
    let complete = loop {
        let Some(read) = read_entries(dir, records) else {
            // When: `read_entries` failed, the listing is incomplete.
            break false;
        };
        if read == 0 {
            // When: `read == 0`, the listing is at its end.
            break true;
        }
        for_each_name(&records[..read], |name| {
            if let Some(fd) = descriptor_number(name).filter(|fd| *fd > 2 && *fd != dir) {
                close_if_inheritable(fd);
            }
        });
    };
    // SAFETY: `dir` was opened above and is closed once here.
    unsafe {
        libc::close(dir);
    }
    complete
}

/// Linux and other systems with `getdents64`: read the next directory records of `dir` into
/// `records`; the byte count, or `None` on failure.
#[cfg(not(target_os = "macos"))]
fn read_entries(dir: libc::c_int, records: &mut [u8]) -> Option<usize> {
    let read =
        // SAFETY: `getdents64` writes at most `records.len()` bytes into `records`.
        unsafe { libc::syscall(libc::SYS_getdents64, dir, records.as_mut_ptr(), records.len()) };
    usize::try_from(read).ok()
}

/// Linux: each `linux_dirent64` name in `records`: an 8-byte inode, 8-byte offset, 2-byte length,
/// 1-byte type, then the NUL-terminated name.
#[cfg(not(target_os = "macos"))]
fn for_each_name(records: &[u8], mut each: impl FnMut(&[u8])) {
    let mut offset = 0;
    while offset + 19 <= records.len() {
        let length = usize::from(u16::from_ne_bytes([records[offset + 16], records[offset + 17]]));
        if length == 0 {
            // When: `length == 0`, the record is malformed and nothing past it can be read.
            return;
        }
        each(&records[offset + 19..(offset + length).min(records.len())]);
        offset += length;
    }
}

/// macOS: read the next directory entries of `dir` into `records` with `__getdirentries64`,
/// the call `readdir` uses; the byte count, or `None` on failure.
#[cfg(target_os = "macos")]
fn read_entries(dir: libc::c_int, records: &mut [u8]) -> Option<usize> {
    extern "C" {
        fn __getdirentries64(
            fd: libc::c_int,
            buf: *mut libc::c_char,
            nbytes: libc::size_t,
            basep: *mut libc::off_t,
        ) -> libc::ssize_t;
    }
    let mut base: libc::off_t = 0;
    let read =
        // SAFETY: `__getdirentries64` writes at most `records.len()` bytes into `records` and
        // one offset into `base`.
        unsafe { __getdirentries64(dir, records.as_mut_ptr().cast(), records.len(), &raw mut base) };
    usize::try_from(read).ok()
}

/// macOS: each `dirent` name in `records`: an 8-byte inode, 8-byte seek offset, 2-byte record
/// length, 2-byte name length, 1-byte type, then the name.
#[cfg(target_os = "macos")]
fn for_each_name(records: &[u8], mut each: impl FnMut(&[u8])) {
    let mut offset = 0;
    while offset + 21 <= records.len() {
        let length = usize::from(u16::from_ne_bytes([records[offset + 16], records[offset + 17]]));
        let name_length =
            usize::from(u16::from_ne_bytes([records[offset + 18], records[offset + 19]]));
        if length == 0 {
            // When: `length == 0`, the record is malformed and nothing past it can be read.
            return;
        }
        let start = offset + 21;
        each(&records[start..(start + name_length).min(records.len())]);
        offset += length;
    }
}

/// The descriptor a listing entry names: its leading ASCII digits, up to a NUL or its end.
fn descriptor_number(name: &[u8]) -> Option<libc::c_int> {
    let digits = name.iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 || name.get(digits).is_some_and(|byte| *byte != 0) {
        // When: `name` is empty or holds more than digits, it is `.`, `..` or not a number.
        return None;
    }
    name[..digits].iter().try_fold(0 as libc::c_int, |fd, byte| {
        fd.checked_mul(10)?.checked_add(libc::c_int::from(byte - b'0'))
    })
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
    /// A test's stand-in for reading the kernel's descriptor maximum.
    pub(crate) static CAP_READ: std::cell::RefCell<Option<Box<dyn Fn() -> io::Result<u64>>>> =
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

#[cfg(test)]
#[path = "pty_direct_exec_tests.rs"]
mod pty_direct_exec_tests;
