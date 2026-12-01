//! Exact-argv check for direct command launches.
//!
//! This binary is its own child: run with `--argv-echo-child OUT IDENTITY`, it
//! writes its argv[0], its controlling terminal, a raw environment value, whether
//! it inherited the parent's held file, its cwd and then each later argument as
//! one line (hex in raw bytes on Unix, UTF-16 code units on Windows) to `OUT`. Run plainly, it spawns itself
//! through `PtyHandle::spawn_command` and compares those lines exactly, so the
//! assertion never depends on shell or console rendering.

#![warn(clippy::min_ident_chars)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sonicterm_io::pty::{CommandSpawn, PtyHandle, ShellSpawnOpts};

const CHILD_FLAG: &str = "--argv-echo-child";

/// One argument as a hex line in the platform's native unit.
fn hex_line(arg: &std::ffi::OsStr) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        arg.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        arg.encode_wide().map(|unit| format!("{unit:04x}")).collect()
    }
}

/// The child's controlling terminal, as the child sees it: `/dev/tty` opened with `O_NOCTTY`
/// (which never acquires one) and its foreground process group compared with the child's own.
/// `owned` when they match, `none` without a controlling terminal, `other` otherwise.
#[cfg(unix)]
fn controlling_terminal() -> &'static str {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(tty) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/tty")
    else {
        // When: `/dev/tty` does not open, the process has no controlling terminal.
        return "none";
    };
    let (foreground, own) =
        // SAFETY: `tcgetpgrp` on the open terminal and `getpgrp` only read process-group ids.
        unsafe { (libc::tcgetpgrp(tty.as_raw_fd()), libc::getpgrp()) };
    if foreground == own {
        "owned"
    } else {
        "other"
    }
}

/// Windows has no controlling terminal to report.
#[cfg(windows)]
fn controlling_terminal() -> &'static str {
    "owned"
}

/// The variable the parent sets to bytes that are not UTF-8 before it spawns this binary.
const RAW_ENV: &str = "SONICTERM_ARGV_ECHO_RAW";

/// The raw value of [`RAW_ENV`] on Unix; Windows variables are UTF-16 and carry a lone surrogate.
#[cfg(unix)]
fn raw_env_value() -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(b"caf\xe9-raw".to_vec())
}

/// The raw value of [`RAW_ENV`] on Windows: a lone surrogate, which is not valid Unicode.
#[cfg(windows)]
fn raw_env_value() -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&[0x0072, 0xD800, 0x0077])
}

/// A file the parent holds without close-on-exec, which the child must not inherit, as
/// `NUMBER:DEV:INO`: its descriptor number in the parent and the device and inode it names.
#[cfg(unix)]
fn held_file_identity(file: &std::fs::File) -> String {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().expect("held file metadata");
    format!("{}:{}:{}", file.as_raw_fd(), metadata.dev(), metadata.ino())
}

/// The device and inode descriptor `number` names in this process, or `None` when no descriptor
/// has it. A raw `F_GETFD` tells an open number from a free one (`EBADF`) without taking it; only
/// an open one is then read through a `File` that is never dropped, so it is never closed.
#[cfg(unix)]
fn descriptor_identity(number: libc::c_int) -> Option<(u64, u64)> {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::MetadataExt;
    let flags =
        // SAFETY: `F_GETFD` on any number only reads flags; a free number fails with `EBADF`.
        unsafe { libc::fcntl(number, libc::F_GETFD) };
    if flags < 0 {
        // When: `flags` is negative, only `EBADF` means the number is free.
        let error = std::io::Error::last_os_error();
        assert_eq!(error.raw_os_error(), Some(libc::EBADF), "F_GETFD({number}) failed: {error}");
        return None;
    }
    let file = std::mem::ManuallyDrop::new(
        // SAFETY: `number` is open, as `F_GETFD` just showed, and this single-threaded child
        // closes nothing meanwhile; the `File` is never dropped, so it never closes the number.
        unsafe { std::fs::File::from_raw_fd(number) },
    );
    let metadata = file.metadata().expect("an open descriptor's metadata");
    Some((metadata.dev(), metadata.ino()))
}

/// Whether the parent's held file, `identity` from [`held_file_identity`], reached this child:
/// the same descriptor number naming the same device and inode, so a number the child reused for
/// its own file never matches.
#[cfg(unix)]
fn holds_file(identity: &str) -> bool {
    let mut parts = identity.split(':').map(|part| part.parse::<u64>().expect("identity part"));
    let (number, device, inode) = (parts.next(), parts.next(), parts.next());
    let number = libc::c_int::try_from(number.expect("descriptor number")).expect("a descriptor");
    descriptor_identity(number) == Some((device.expect("device"), inode.expect("inode")))
}

/// Child mode: record argv[0], the controlling terminal, the raw variable, whether the parent's
/// held file was inherited, the cwd and every argument after the output path and the identity.
fn run_child(args: &[OsString]) {
    let out = PathBuf::from(&args[0]);
    let identity = args[1].to_string_lossy().into_owned();
    let cwd = std::env::current_dir().expect("child cwd");
    let program = std::env::args_os().next().unwrap_or_default();
    let mut text = hex_line(&program);
    text.push('\n');
    text.push_str(controlling_terminal());
    text.push('\n');
    text.push_str(&hex_line(&std::env::var_os(RAW_ENV).unwrap_or_default()));
    text.push('\n');
    #[cfg(unix)]
    let inherited = !identity.is_empty() && holds_file(&identity);
    #[cfg(windows)]
    let inherited = {
        let _ = &identity;
        false
    };
    text.push_str(if inherited { "inherited" } else { "isolated" });
    text.push('\n');
    text.push_str(&hex_line(cwd.as_os_str()));
    text.push('\n');
    for arg in &args[2..] {
        text.push_str(&hex_line(arg));
        text.push('\n');
    }
    // Write then rename, so the parent never reads a partial file.
    let partial = out.with_extension("partial");
    std::fs::write(&partial, text).expect("write argv record");
    std::fs::rename(&partial, &out).expect("publish argv record");
}

/// The arguments whose exact delivery the launch contract promises.
fn tricky_args() -> Vec<OsString> {
    let mut args: Vec<OsString> =
        ["a b", "\"quoted\"", "back\\slash\\", "", "-T", "é漢字", "trail\\\"quote", "--hold"]
            .iter()
            .map(OsString::from)
            .collect();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        args.push(OsString::from_vec(b"raw-\xff\xfe".to_vec()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        args.push(OsString::from_wide(&[0x0061, 0xD800, 0x0062]));
    }
    args
}

/// Parent mode: spawn this binary through `spawn_command` and compare its record.
fn run_parent() {
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("argv.txt");
    let expected = tricky_args();
    // The child must see this value byte for byte, from the one environment snapshot.
    // SAFETY: this binary has no harness and no other thread, so nothing reads the environment
    // while it is written.
    unsafe { std::env::set_var(RAW_ENV, raw_env_value()) };
    // A file held without close-on-exec, which the direct launch must not hand to the child.
    let held = std::fs::File::create(root.path().join("held")).expect("held file");
    #[cfg(unix)]
    let identity = {
        use std::os::fd::AsRawFd;
        let cleared =
            // SAFETY: clearing `FD_CLOEXEC` on a descriptor this test owns only changes its flags.
            unsafe { libc::fcntl(held.as_raw_fd(), libc::F_SETFD, 0) };
        assert_eq!(cleared, 0, "the held file is inheritable");
        held_file_identity(&held)
    };
    #[cfg(windows)]
    let identity = String::new();
    let mut args = vec![OsString::from(CHILD_FLAG), out.clone().into_os_string(), identity.into()];
    args.extend(expected.iter().cloned());
    let spawn = CommandSpawn {
        program: std::env::current_exe().expect("current exe").into_os_string(),
        args,
        cwd: root.path().to_path_buf(),
    };
    let pty = PtyHandle::spawn_command(&spawn, 120, 30, &ShellSpawnOpts::default())
        .expect("spawn argv echo child");
    #[cfg(unix)]
    {
        // The child's copy was marked, not the parent's: the parent still holds its file.
        use std::os::fd::AsRawFd;
        let flags =
            // SAFETY: `F_GETFD` only reads the flags of the descriptor `held` owns.
            unsafe { libc::fcntl(held.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags, 0, "the parent's held file is still open and inheritable");
    }
    #[cfg(windows)]
    {
        // ConPTY's inherited-cursor query must receive a position reply before the child runs.
        let _ = pty.send_input_nonblocking(b"\x1b[1;1R".to_vec());
    }
    let record = wait_for_record(&pty, &out);
    drop(pty);
    let mut lines = record.lines();
    let program_line = lines.next().expect("argv[0] line");
    assert_eq!(
        program_line,
        hex_line(spawn.program.as_os_str()),
        "argv[0] is the resolved program path"
    );
    assert_eq!(lines.next(), Some("owned"), "the PTY is the child's controlling terminal");
    assert_eq!(lines.next(), Some(hex_line(&raw_env_value()).as_str()), "the raw variable arrives");
    assert_eq!(lines.next(), Some("isolated"), "the held file is not inherited");
    drop(held);
    let cwd_line = lines.next().expect("cwd line");
    let canonical_root = std::fs::canonicalize(root.path()).expect("canonical root");
    let canonical_child = decode_path(cwd_line);
    assert_eq!(
        std::fs::canonicalize(canonical_child).expect("canonical child cwd"),
        canonical_root,
        "the child must start in the requested cwd"
    );
    let received: Vec<&str> = lines.collect();
    let wanted: Vec<String> = expected.iter().map(|arg| hex_line(arg)).collect();
    assert_eq!(received, wanted, "the child must receive every argument exactly");
    println!("argv_echo: {} arguments delivered exactly", wanted.len());
}

/// Poll for the child's record while draining PTY output, within a fixed bound.
fn wait_for_record(pty: &PtyHandle, out: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        while pty.out_rx.try_recv().is_ok() {}
        if let Ok(text) = std::fs::read_to_string(out) {
            // When: the record exists, the child finished its atomic rename.
            return text;
        }
        assert!(Instant::now() < deadline, "the argv echo child wrote no record in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Decode a hex cwd line back into a path.
fn decode_path(line: &str) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let bytes: Vec<u8> = (0..line.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&line[index..index + 2], 16).expect("hex byte"))
            .collect();
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<u16> = (0..line.len())
            .step_by(4)
            .map(|index| u16::from_str_radix(&line[index..index + 4], 16).expect("hex unit"))
            .collect();
        PathBuf::from(OsString::from_wide(&units))
    }
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|first| first == CHILD_FLAG) {
        // When: the first argument is the child flag, this process is the spawned echo child.
        run_child(&args[1..]);
        return;
    }
    run_parent();
}
