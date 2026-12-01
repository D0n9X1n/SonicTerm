//! Unix: start a launcher's resolved program on its own PTY with `execve` alone, never a shell.
//!
//! libc's `execvp` (which `std::process::Command` and `portable-pty` end in) retries a file the
//! kernel refuses with `ENOEXEC` through `/bin/sh`, even for an absolute path, on macOS and glibc.
//! A direct launch promises never to run a shell, so the child here calls `execve` itself from the
//! last `pre_exec` step: success replaces the child before std's own exec runs, and a failure is
//! returned and reaches the caller through std's close-on-exec error pipe, after std reaps it.
//!
//! SonicTerm opens the PTY pair itself, so the child gets the slave descriptor already held and
//! never reopens it by name (a name needs `/proc` on musl).

use std::ffi::{CString, OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use portable_pty::{MasterPty, PtySize};

use super::ChildEnvironment;

/// The largest descriptor table the macOS sweep walks one number at a time (2^20); a larger table
/// refuses the launch rather than stall it.
#[cfg(target_os = "macos")]
const SWEEP_LIMIT: u32 = 1 << 20;

/// How the child marks every inherited descriptor above stderr close-on-exec. No bound is read
/// before the fork: the child reads its own descriptor table, so a descriptor another thread opens
/// meanwhile, or one above a limit lowered since it was opened, is still found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SweepPlan {
    /// Linux: try one `close_range(CLOSE_RANGE_CLOEXEC)` call before listing `/proc/self/fd`;
    /// ignored elsewhere. Only a test turns it off, to reach the listing.
    try_close_range: bool,
}

impl SweepPlan {
    /// The plan every launch uses.
    pub(super) fn current() -> Self {
        Self { try_close_range: true }
    }
}

/// A PTY pair SonicTerm opened itself: the master it keeps, and the slave the child takes.
pub(super) struct DirectPty {
    /// The master end, close-on-exec.
    master: OwnedFd,
    /// The slave end, close-on-exec and opened `O_NOCTTY`; dropped once the child
    /// holds it, so the master reads end of file when the child's side closes.
    slave: OwnedFd,
}

impl DirectPty {
    /// Open a pair at `cols` x `rows`. Each end is created close-on-exec by the call that opens
    /// it (`O_CLOEXEC`), so a child another thread spawns meanwhile never inherits either; the slave
    /// is opened `O_NOCTTY`, so it never becomes SonicTerm's own controlling terminal.
    pub(super) fn open(cols: u16, rows: u16) -> io::Result<Self> {
        let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
        let raw_master =
            // SAFETY: `posix_openpt` takes only open flags and returns a new descriptor or -1.
            unsafe { libc::posix_openpt(flags) };
        if raw_master < 0 {
            // When: `raw_master` from `posix_openpt` is negative, no pair exists.
            return Err(io::Error::last_os_error());
        }
        let master =
            // SAFETY: a non-negative `raw_master` is a new descriptor this pair alone owns.
            unsafe { OwnedFd::from_raw_fd(raw_master) };
        let granted =
            // SAFETY: `grantpt` and `unlockpt` on the live master change only its slave's access.
            unsafe {
                libc::grantpt(master.as_raw_fd()) == 0 && libc::unlockpt(master.as_raw_fd()) == 0
            };
        if !granted {
            // When: `granted` is false, the slave cannot be opened, so the pair is closed.
            return Err(io::Error::last_os_error());
        }
        let slave = open_slave(&master, flags)?;
        let size = PtySize { rows, cols, pixel_width: 0, pixel_height: 0 };
        set_window_size(master.as_raw_fd(), size)?;
        Ok(Self { master, slave })
    }

    /// Hand the master to the caller as a `portable-pty` master; the slave is dropped here.
    pub(super) fn into_master(self) -> DirectMaster {
        drop(self.slave);
        DirectMaster { master: self.master }
    }
}

/// Open `master`'s slave with `flags`. Linux 4.13+ opens it from the master itself
/// (`TIOCGPTPEER`), with no name and no `/proc`; otherwise it is opened by the name read from the
/// master (`ptsname_r` on Linux, `TIOCPTYGNAME` on macOS).
fn open_slave(master: &OwnedFd, flags: libc::c_int) -> io::Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    {
        let peer =
            // SAFETY: `TIOCGPTPEER` on the live master takes open flags and returns a new
            // descriptor or -1.
            unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER as _, flags) };
        if peer >= 0 {
            // When: `peer` is non-negative, the kernel opened the slave from the master.
            let slave =
                // SAFETY: a non-negative `peer` is a new descriptor this pair alone owns.
                unsafe { OwnedFd::from_raw_fd(peer) };
            return Ok(slave);
        }
    }
    let name = slave_name(master)?;
    let raw_slave =
        // SAFETY: `name` is a NUL-terminated path, and `open` returns a new descriptor or -1.
        unsafe { libc::open(name.as_ptr(), flags) };
    if raw_slave < 0 {
        // When: `raw_slave` from `open` is negative, the slave could not be opened.
        return Err(io::Error::last_os_error());
    }
    let slave =
        // SAFETY: a non-negative `raw_slave` is a new descriptor this pair alone owns.
        unsafe { OwnedFd::from_raw_fd(raw_slave) };
    Ok(slave)
}

/// The path of `master`'s slave, as Linux's `ptsname_r` reads it from the master.
#[cfg(target_os = "linux")]
fn slave_name(master: &OwnedFd) -> io::Result<CString> {
    let mut buffer = [0 as libc::c_char; 128];
    let status =
        // SAFETY: `ptsname_r` writes at most `buffer.len()` bytes, NUL-terminated, into `buffer`.
        unsafe { libc::ptsname_r(master.as_raw_fd(), buffer.as_mut_ptr(), buffer.len()) };
    if status != 0 {
        // When: `status` from `ptsname_r` is nonzero, the master has no slave name.
        return Err(io::Error::from_raw_os_error(status));
    }
    let name =
        // SAFETY: a successful `ptsname_r` left a NUL-terminated string in `buffer`.
        unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) };
    Ok(name.to_owned())
}

/// The path of `master`'s slave, as macOS's `TIOCPTYGNAME` reads it from the master.
#[cfg(target_os = "macos")]
fn slave_name(master: &OwnedFd) -> io::Result<CString> {
    let mut buffer = [0 as libc::c_char; 128];
    let status =
        // SAFETY: `TIOCPTYGNAME` writes the slave's NUL-terminated path, at most 128 bytes.
        unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCPTYGNAME as _, buffer.as_mut_ptr()) };
    if status != 0 {
        // When: `status` from `TIOCPTYGNAME` is nonzero, the master has no slave name.
        return Err(io::Error::last_os_error());
    }
    let name =
        // SAFETY: a successful `TIOCPTYGNAME` left a NUL-terminated string in `buffer`.
        unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) };
    Ok(name.to_owned())
}

/// Other Unixes: `ptsname`, copied at once.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn slave_name(master: &OwnedFd) -> io::Result<CString> {
    let pointer =
        // SAFETY: `ptsname` on the live master returns a NUL-terminated string or null.
        unsafe { libc::ptsname(master.as_raw_fd()) };
    if pointer.is_null() {
        // When: `pointer` from `ptsname` is null, the master has no slave name.
        return Err(io::Error::last_os_error());
    }
    let name =
        // SAFETY: a non-null `pointer` is a NUL-terminated string, copied at once.
        unsafe { std::ffi::CStr::from_ptr(pointer) };
    Ok(name.to_owned())
}

/// Set the window size of the terminal whose master is `master`.
fn set_window_size(master: RawFd, size: PtySize) -> io::Result<()> {
    let window = libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.pixel_width,
        ws_ypixel: size.pixel_height,
    };
    let status =
        // SAFETY: `TIOCSWINSZ` reads one `winsize` from a live local.
        unsafe { libc::ioctl(master, libc::TIOCSWINSZ as _, &raw const window) };
    if status != 0 {
        // When: `status` from `TIOCSWINSZ` is nonzero, the size was not applied.
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `values` as NUL-terminated C strings; an interior NUL is `InvalidInput`.
fn c_strings<'value>(values: impl Iterator<Item = &'value OsStr>) -> io::Result<Vec<CString>> {
    values
        .map(|value| {
            CString::new(value.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
        })
        .collect()
}

/// A null-terminated pointer array over `strings`, which must outlive it.
fn pointers(strings: &[CString]) -> Vec<*const libc::c_char> {
    strings.iter().map(|string| string.as_ptr()).chain(std::iter::once(std::ptr::null())).collect()
}

/// The child's argv and envp pointer arrays, built before the fork and only read after it.
struct ExecArgs {
    /// The program path, argv and environment strings the arrays point into.
    _strings: (CString, Vec<CString>, Vec<CString>),
    /// `execve`'s path.
    program: *const libc::c_char,
    /// `execve`'s argv.
    argv: Vec<*const libc::c_char>,
    /// `execve`'s envp.
    envp: Vec<*const libc::c_char>,
}

// SAFETY: the pointers point into `_strings`, which moves with them and is never mutated, so the
// arrays stay valid in whichever thread `Command::spawn` runs the hook from.
unsafe impl Send for ExecArgs {}
// SAFETY: as above; the hook only reads the arrays.
unsafe impl Sync for ExecArgs {}

impl ExecArgs {
    /// Build argv (`program`, then `args`) and `NAME=value` envp from `env`.
    fn new(program: &Path, args: &[OsString], env: &ChildEnvironment) -> io::Result<Self> {
        let path = c_strings(std::iter::once(program.as_os_str()))?.remove(0);
        let argv_strings = c_strings(
            std::iter::once(program.as_os_str()).chain(args.iter().map(OsString::as_os_str)),
        )?;
        let pairs: Vec<OsString> = env
            .vars()
            .iter()
            .map(|(name, value)| {
                let mut pair = name.clone();
                pair.push("=");
                pair.push(value);
                pair
            })
            .collect();
        let envp_strings = c_strings(pairs.iter().map(OsString::as_os_str))?;
        let argv = pointers(&argv_strings);
        let envp = pointers(&envp_strings);
        let program = path.as_ptr();
        Ok(Self { _strings: (path, argv_strings, envp_strings), program, argv, envp })
    }
}

/// Start `program` (resolved and absolute) with `args` in `cwd` and exactly `env`, as the session
/// leader of `pty`'s slave, which becomes its controlling terminal and its stdin, stdout and
/// stderr. Returns the child, or the error `execve` or a setup step reported, with nothing run.
pub(super) fn spawn_direct(
    pty: &DirectPty,
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &ChildEnvironment,
    plan: SweepPlan,
) -> io::Result<std::process::Child> {
    let exec = ExecArgs::new(program, args, env)?;
    let slave = pty.slave.as_raw_fd();
    let mut command = std::process::Command::new(program);
    // std's own steps run before the hook: `chdir` here; stdio stays inherited, and the hook moves
    // the slave onto 0-2 itself after it becomes the controlling terminal.
    command.current_dir(cwd).env_clear();
    // SAFETY: the hook runs in the forked child before exec and calls only async-signal-safe
    // functions on memory built before the fork; it allocates nothing and takes no lock.
    unsafe {
        command.pre_exec(move || Err(child_setup(slave, plan, &exec)));
    }
    command.spawn()
}

/// In the forked child: reset signals, lead a new session with `slave` as its controlling
/// terminal on 0-2, mark every other descriptor close-on-exec, then `execve`. Returns only on
/// failure, with the error std reports to the parent as the spawn error.
///
/// # Safety
///
/// Call it only in a forked child, between fork and exec, with `exec` built before the fork.
// SAFETY: the caller upholds the contract above; each call inside states its own.
unsafe fn child_setup(slave: RawFd, plan: SweepPlan, exec: &ExecArgs) -> io::Error {
    for signal in
        [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM]
    {
        // A disposition left over from SonicTerm's own handlers would change the program's signals.
        let _ =
            // SAFETY: resetting a disposition is async-signal-safe and touches only this process.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    let empty: libc::sigset_t =
        // SAFETY: a zeroed `sigset_t` is the empty set, and `sigprocmask` only reads it.
        unsafe { std::mem::zeroed() };
    // A mask inherited from the forking thread would block signals the program expects.
    let _ =
        // SAFETY: unblocking every signal touches only this process's mask.
        unsafe { libc::sigprocmask(libc::SIG_SETMASK, &raw const empty, std::ptr::null_mut()) };
    let session =
        // SAFETY: `setsid` makes this child a new session's leader with no controlling terminal.
        unsafe { libc::setsid() };
    if session < 0 {
        // When: `session` from `setsid` is negative, the child cannot take the terminal, so nothing runs.
        return io::Error::last_os_error();
    }
    let acquired =
        // SAFETY: `TIOCSCTTY` on the held slave makes it this session leader's controlling terminal.
        unsafe { libc::ioctl(slave, libc::TIOCSCTTY as _, 0) };
    if acquired < 0 {
        // When: `acquired` from `TIOCSCTTY` is negative, the program would have no terminal, so nothing runs.
        return io::Error::last_os_error();
    }
    for target in 0..=2 {
        let copied =
            // SAFETY: `dup2` of the held `slave` onto a standard number only replaces that number.
            unsafe { libc::dup2(slave, target) };
        if copied < 0 {
            // When: `copied` from `dup2` is negative, a standard stream would be missing, so nothing runs.
            return io::Error::last_os_error();
        }
        // `dup2` onto the same number keeps its close-on-exec flag, so it is cleared here, including
        // when `openpty` returned the slave as 0, 1 or 2.
        let cleared =
            // SAFETY: clearing `FD_CLOEXEC` on a standard descriptor only changes its flags.
            unsafe { libc::fcntl(target, libc::F_SETFD, 0) };
        if cleared < 0 {
            // When: `cleared` is negative, that stream would close at exec, so nothing runs.
            return io::Error::last_os_error();
        }
    }
    let swept =
        // SAFETY: this is the forked child before exec, as the sweep requires; it only sets flags.
        unsafe { mark_inherited_cloexec(plan) };
    if let Err(error) = swept {
        // When: `swept` is an error, a descriptor could leak, so nothing runs.
        return error;
    }
    // `execve` replaces the process on success, so reaching the next line means it failed.
    let _ =
        // SAFETY: the path and both arrays are NUL-terminated and point into strings built before
        // the fork, which outlive the call.
        unsafe { libc::execve(exec.program, exec.argv.as_ptr(), exec.envp.as_ptr()) };
    io::Error::last_os_error()
}

/// Mark every descriptor from 3 up close-on-exec, never closing one: closing a descriptor the
/// macOS kernel guards kills the process, and std's error pipe must stay open until the exec.
/// Linux marks them with one `close_range` call, or, where that is missing or refused, lists them
/// from the calling process's own `/proc/self/fd`; with neither, the launch is refused.
///
/// # Safety
///
/// Call it only in a forked child between fork and exec, or in a process none of whose
/// descriptors above stderr must survive its next exec.
#[cfg(target_os = "linux")]
// SAFETY: the caller upholds the contract above; each call inside states its own.
unsafe fn mark_inherited_cloexec(plan: SweepPlan) -> io::Result<()> {
    let marked_all = plan.try_close_range && {
        // SAFETY: as this function requires; `close_range` only sets descriptor flags.
        unsafe { close_range_cloexec() }
    };
    if marked_all {
        // When: `marked_all`, `close_range` marked every descriptor from 3 up, so nothing is left.
        return Ok(());
    }
    // SAFETY: as this function requires; the listing only opens, reads and sets flags.
    unsafe { mark_listed_cloexec() }
}

/// macOS: walk the calling process's own descriptor table, every open number of which is below
/// the table's size, read from the kernel by the child itself; a table above `SWEEP_LIMIT`
/// refuses the launch.
///
/// # Safety
///
/// As for the Linux sweep.
#[cfg(target_os = "macos")]
// SAFETY: the caller upholds the contract above; each call inside states its own.
unsafe fn mark_inherited_cloexec(_plan: SweepPlan) -> io::Result<()> {
    let table_end = own_table_end()?;
    for descriptor in 3..table_end {
        // SAFETY: as this function requires; a closed number is passed over.
        unsafe { mark_cloexec(descriptor) }?;
    }
    Ok(())
}

/// Other Unixes have no way here to find every descriptor, so the launch is refused.
///
/// # Safety
///
/// No requirement; it changes nothing.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
// SAFETY: it calls nothing.
unsafe fn mark_inherited_cloexec(_plan: SweepPlan) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::ENOSYS))
}

/// Linux: mark every descriptor from 3 up close-on-exec with one `close_range` call (5.11+).
///
/// # Safety
///
/// As for `mark_inherited_cloexec`.
#[cfg(target_os = "linux")]
// SAFETY: the caller upholds the contract above.
unsafe fn close_range_cloexec() -> bool {
    // SAFETY: `close_range` with `CLOSE_RANGE_CLOEXEC` only sets descriptor flags.
    unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) == 0 }
}

/// Linux: mark close-on-exec every descriptor from 3 up that `/proc/self/fd` lists. The listing is
/// opened by the calling process and checked to be that process's own table, then read into a
/// stack buffer, so nothing is allocated; it is itself close-on-exec.
///
/// # Safety
///
/// As for `mark_inherited_cloexec`.
#[cfg(target_os = "linux")]
// SAFETY: the caller upholds the contract above; each call inside states its own.
unsafe fn mark_listed_cloexec() -> io::Result<()> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
    let listing =
        // SAFETY: the path is NUL-terminated, and `open` returns a new descriptor or -1.
        unsafe { libc::open(c"/proc/self/fd".as_ptr(), flags) };
    if listing < 0 {
        // When: `listing` is negative, no table can be listed, so the launch is refused.
        return Err(io::Error::last_os_error());
    }
    // A listing that is not this process's table would mark nothing and still succeed.
    listing_is_own_table(listing)?;
    let mut buffer = [0_u8; 4096];
    loop {
        let read =
            // SAFETY: `getdents64` writes at most `buffer.len()` bytes into `buffer`.
            unsafe {
                libc::syscall(libc::SYS_getdents64, listing, buffer.as_mut_ptr(), buffer.len())
            };
        if read < 0 {
            // When: `read` is negative, the listing failed, so the launch is refused.
            return Err(io::Error::last_os_error());
        }
        if read == 0 {
            // When: `read` is zero, every entry was listed; the listing closes at the exec.
            return Ok(());
        }
        let filled = usize::try_from(read).unwrap_or(0).min(buffer.len());
        for_each_listed(&buffer[..filled], |descriptor| {
            // SAFETY: as this function requires; a closed number is passed over.
            unsafe { mark_cloexec(descriptor) }
        })?;
    }
}

/// Linux: refuse a listing that is not the calling process's own descriptor table, such as an
/// empty directory mounted over `/proc/self/fd`, or another process's table. It must be on procfs,
/// and it must hold, at its number, a pipe this process has just made: only this process holds
/// that pipe, so a table that lists it is this process's own. The pipe is closed again; it is the
/// hook's own, not an inherited descriptor.
#[cfg(target_os = "linux")]
fn listing_is_own_table(listing: libc::c_int) -> io::Result<()> {
    let mut filesystem: libc::statfs =
        // SAFETY: `statfs` is plain integers, so all zeroes is a valid value for `fstatfs` to fill.
        unsafe { std::mem::zeroed() };
    let status =
        // SAFETY: `fstatfs` on the open listing only fills the live local `filesystem`.
        unsafe { libc::fstatfs(listing, &raw mut filesystem) };
    if status != 0 {
        // When: `status` from `fstatfs` is nonzero, the listing's filesystem is unknown.
        return Err(io::Error::last_os_error());
    }
    // `f_type` and the magic differ in width and sign between glibc and musl; both hold the value.
    #[allow(clippy::unnecessary_cast)]
    let on_procfs = filesystem.f_type as u64 == libc::PROC_SUPER_MAGIC as u64;
    if !on_procfs {
        // When: `on_procfs` is false, the path is not procfs, so it lists no descriptor table.
        return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
    }
    let mut ends: [libc::c_int; 2] = [-1, -1];
    let made =
        // SAFETY: `pipe2` writes two new descriptors into the two-element local `ends`, or fails.
        unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) };
    if made != 0 {
        // When: `made` is nonzero, no pipe exists to prove the table with, so it is refused.
        return Err(io::Error::last_os_error());
    }
    let proven = lists_descriptor(listing, ends[0]);
    for end in ends {
        // The pipe is this hook's own, made above; closing it touches nothing inherited.
        let _ =
            // SAFETY: `end` is one of the two descriptors `pipe2` just made, closed once.
            unsafe { libc::close(end) };
    }
    proven
}

/// Whether `listing`'s entry named by `descriptor`'s number leads to the file `descriptor` is open
/// on, by device and inode; `ENOTSUP` when the entry is missing or names something else.
#[cfg(target_os = "linux")]
fn lists_descriptor(listing: libc::c_int, descriptor: libc::c_int) -> io::Result<()> {
    let mut held: libc::stat =
        // SAFETY: `stat` is plain integers, so all zeroes is a valid value for `fstat` to fill.
        unsafe { std::mem::zeroed() };
    let mut entry: libc::stat =
        // SAFETY: as above, for `fstatat` to fill.
        unsafe { std::mem::zeroed() };
    let mut digits = [0_u8; 12];
    let name = decimal_name(descriptor, &mut digits);
    let read =
        // SAFETY: `fstat` and `fstatat` only fill the live locals; `name` is NUL-terminated and
        // names an entry of the open listing, followed as a link to what it is open on.
        unsafe {
            libc::fstat(descriptor, &raw mut held) == 0
                && libc::fstatat(listing, name.as_ptr(), &raw mut entry, 0) == 0
        };
    if !read {
        // When: `read` is false, the listing has no entry for `descriptor`, so it is not ours.
        return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
    }
    if (entry.st_dev, entry.st_ino) != (held.st_dev, held.st_ino) {
        // When: the entry's `st_dev`/`st_ino` differ from `held`'s, another table is listed.
        return Err(io::Error::from_raw_os_error(libc::ENOTSUP));
    }
    Ok(())
}

/// `number` (not negative) in decimal as a NUL-terminated name written into `buffer`, which
/// holds the longest `c_int` and its NUL; nothing is allocated.
#[cfg(any(target_os = "linux", test))]
fn decimal_name(number: libc::c_int, buffer: &mut [u8; 12]) -> &std::ffi::CStr {
    let mut remaining = number.unsigned_abs();
    let mut start = buffer.len() - 1;
    buffer[start] = 0;
    loop {
        start -= 1;
        // A digit is below ten, so it fits a byte.
        buffer[start] = b'0' + u8::try_from(remaining % 10).unwrap_or(0);
        remaining /= 10;
        if remaining == 0 {
            // When: `remaining` is zero, every digit of `number` is written.
            break;
        }
    }
    std::ffi::CStr::from_bytes_with_nul(&buffer[start..]).unwrap_or_default()
}

/// Call `each` with every descriptor number from 3 up that the `linux_dirent64` records in
/// `records` name; `.` and `..` name none and are skipped, and a malformed record is `EIO`.
#[cfg(any(target_os = "linux", test))]
fn for_each_listed(
    records: &[u8],
    mut each: impl FnMut(libc::c_int) -> io::Result<()>,
) -> io::Result<()> {
    // A record is its inode (8 bytes), offset (8), length (2) and type (1), then the name.
    const NAME_AT: usize = 19;
    let malformed = || io::Error::from_raw_os_error(libc::EIO);
    let mut offset = 0;
    while offset < records.len() {
        let length_bytes = records.get(offset + 16..offset + 18).ok_or_else(malformed)?;
        let length = usize::from(u16::from_ne_bytes([length_bytes[0], length_bytes[1]]));
        if length <= NAME_AT {
            // When: `length` leaves no room for a name, the record is malformed.
            return Err(malformed());
        }
        let record = records.get(offset..offset + length).ok_or_else(malformed)?;
        let name = record[NAME_AT..].split(|byte| *byte == 0).next().unwrap_or_default();
        if let Some(descriptor) = descriptor_number(name).filter(|descriptor| *descriptor > 2) {
            each(descriptor)?;
        }
        offset += length;
    }
    Ok(())
}

/// The descriptor number a `/proc/self/fd` entry names; `None` for `.`, `..` or any other name.
#[cfg(any(target_os = "linux", test))]
fn descriptor_number(name: &[u8]) -> Option<libc::c_int> {
    if name.is_empty() {
        // When: `name` is empty, it names no descriptor.
        return None;
    }
    name.iter().try_fold(0, |number: libc::c_int, byte| {
        let digit = libc::c_int::from(byte.checked_sub(b'0').filter(|digit| *digit <= 9)?);
        number.checked_mul(10)?.checked_add(digit)
    })
}

/// macOS: the size of the calling process's own descriptor table, which every open number is
/// below, from its kernel record (`proc_pidinfo`, a wrapper of the `proc_info` system call).
#[cfg(target_os = "macos")]
fn own_table_end() -> io::Result<libc::c_int> {
    let mut info: libc::proc_bsdinfo =
        // SAFETY: `proc_bsdinfo` is plain integers and bytes, so all zeroes is a valid value.
        unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>())
        .map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    let filled =
        // SAFETY: `info` is a live local of exactly `size` bytes for the kernel record.
        unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTBSDINFO,
                0,
                (&raw mut info).cast(),
                size,
            )
        };
    if filled == 0 {
        // When: `filled` is zero, the kernel gave no record (`errno` says why), so nothing runs.
        return Err(io::Error::last_os_error());
    }
    if filled != size {
        // When: `filled` is short of `size`, the record is incomplete, so the launch is refused.
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    table_end_within_limit(info.pbi_nfiles)
}

/// The walk's end for a table of `table_size` entries, or `EOVERFLOW` above `SWEEP_LIMIT`.
#[cfg(target_os = "macos")]
fn table_end_within_limit(table_size: u32) -> io::Result<libc::c_int> {
    if table_size > SWEEP_LIMIT {
        // When: `table_size` is above `SWEEP_LIMIT`, the table is too large to walk.
        return Err(io::Error::from_raw_os_error(libc::EOVERFLOW));
    }
    libc::c_int::try_from(table_size).map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))
}

/// Mark `descriptor` close-on-exec when it is open; a closed number (`EBADF`) is passed over, and
/// any other failure is returned, since the descriptor could then cross the exec.
///
/// # Safety
///
/// As for `mark_inherited_cloexec`.
// SAFETY: the caller upholds the contract above; each call inside states its own.
unsafe fn mark_cloexec(descriptor: libc::c_int) -> io::Result<()> {
    let flags =
        // SAFETY: `F_GETFD` on any number only reads flags; a closed number fails with `EBADF`.
        unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
    if flags < 0 {
        // When: `flags` is negative, only `EBADF` (no such descriptor) is safe to pass over.
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EBADF) {
            // When: `error` is `EBADF`, no descriptor has this number.
            return Ok(());
        }
        return Err(error);
    }
    if flags & libc::FD_CLOEXEC != 0 {
        // When: `flags` has `FD_CLOEXEC`, the descriptor already closes at exec.
        return Ok(());
    }
    let status =
        // SAFETY: setting `FD_CLOEXEC` on an open descriptor only changes its flags.
        unsafe { libc::fcntl(descriptor, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if status < 0 {
        // When: `status` is negative, the descriptor would cross the exec, so nothing runs.
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The master end of a direct launch's PTY, as `portable-pty`'s master trait sees it.
pub(super) struct DirectMaster {
    /// The master descriptor.
    master: OwnedFd,
}

/// A duplicate of the master for reading, mapping `EIO` (the slave side closed) to end of file.
struct MasterReader(std::fs::File);

impl Read for MasterReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            // `EIO` means every slave descriptor closed: the child's side of the terminal is gone.
            Err(error) if error.raw_os_error() == Some(libc::EIO) => Ok(0),
            other => other,
        }
    }
}

impl MasterPty for DirectMaster {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        Ok(set_window_size(self.master.as_raw_fd(), size)?)
    }

    fn get_size(&self) -> anyhow::Result<PtySize> {
        let mut window = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
        let status =
            // SAFETY: `TIOCGWINSZ` writes one `winsize` into a live local.
            unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCGWINSZ as _, &raw mut window) };
        if status != 0 {
            // When: `status` from `TIOCGWINSZ` is nonzero, there is no size to report.
            return Err(io::Error::last_os_error().into());
        }
        Ok(PtySize {
            rows: window.ws_row,
            cols: window.ws_col,
            pixel_width: window.ws_xpixel,
            pixel_height: window.ws_ypixel,
        })
    }

    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        let copy = self.master.try_clone()?;
        Ok(Box::new(MasterReader(std::fs::File::from(copy))))
    }

    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        // The input writer is a silent duplicate of `as_raw_fd` (`pty_writer`), never this.
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        let leader =
            // SAFETY: `tcgetpgrp` on the live master only reads its foreground process group.
            unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        (leader > 0).then_some(leader)
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.master.as_raw_fd())
    }

    fn tty_name(&self) -> Option<PathBuf> {
        // The name is read from the master, so it needs no slave and no `/proc`.
        let name = slave_name(&self.master).ok()?;
        Some(PathBuf::from(OsStr::from_bytes(name.as_bytes())))
    }
}

#[cfg(test)]
#[path = "pty_direct_tests.rs"]
mod pty_direct_tests;
