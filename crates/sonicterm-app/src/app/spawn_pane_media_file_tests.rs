//! Filesystem media pass through the same APC and pane worker as direct images.

use super::super::spawn_pane_tests::pane_and_worker_handles;
#[cfg(unix)]
use super::spawn_pane_media_tests::png;
use super::spawn_pane_media_tests::run;
#[cfg(unix)]
use super::*;
use base64::Engine;
use std::path::Path;

/// Encode the actual path bytes, including non-UTF-8 bytes in refusal fixtures.
fn file_wire(control: &str, path: &Path) -> String {
    let payload =
        base64::engine::general_purpose::STANDARD.encode(path.as_os_str().as_encoded_bytes());
    format!("\x1b_G{control},i=31;{payload}\x1b\\")
}

/// On Windows neither medium may consult a local path, even one holding valid pixels.
#[cfg(windows)]
#[test]
fn kitty_windows_file_media_are_unsupported() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("tty-graphics-protocol-pixel");
    std::fs::write(&path, [1, 2, 3]).unwrap();
    for medium in ["f", "t"] {
        let (pane, handles) = pane_and_worker_handles();
        let wire = file_wire(&format!("a=T,t={medium},f=24,s=1,v=1"), &path);
        assert!(run(&handles, wire.as_bytes()).starts_with(b"\x1b_Gi=31;ENOTSUPPORTED:"));
        assert_eq!(std::fs::read(&path).unwrap(), [1, 2, 3]);
        assert!(pane.inline_images.lock().is_empty());
    }
}

/// Neither the reply nor a partial store can distinguish different file-access failures.
#[cfg(unix)]
fn assert_bad_file(control: &str, path: &Path) {
    let (pane, handles) = pane_and_worker_handles();
    let reply = run(&handles, file_wire(control, path).as_bytes());
    assert_eq!(
        String::from_utf8(reply).unwrap(),
        "\x1b_Gi=31;EBADF:Failed to read image file\x1b\\"
    );
    assert!(pane.inline_images.lock().is_empty());
}

/// Non-temporary symlinks resolve to the file. S selects exactly one PNG after a prefix;
/// the worker opens it only in the unlocked decode step, not while parsing the APC.
#[cfg(unix)]
#[test]
fn kitty_file_png_range_and_symlink_decode_outside_locks() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("picture");
    let link = scratch.path().join("link");
    let bytes = png();
    std::fs::write(&path, [b"skip".as_slice(), &bytes, b"tail"].concat()).unwrap();
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let (pane, handles) = pane_and_worker_handles();
    let wire = file_wire(&format!("a=T,t=f,f=100,O=4,S={}", bytes.len()), &link);
    let mut attempts = 0;
    let mut replies = Vec::new();
    process_pane_vt_batch_with(
        &handles,
        wire.as_bytes(),
        None,
        &mut None,
        &mut SyncLatch::default(),
        |event| {
            assert!(handles.parser.try_lock().is_some());
            assert!(handles.inline_images.try_lock().is_some());
            attempts += 1;
            crate::app::media::decode_inline_image(event)
        },
        |_| {},
        Instant::now,
        |reply| replies.extend(reply),
    );
    assert_eq!(attempts, 1);
    assert_eq!(replies, b"\x1b_Gi=31;OK\x1b\\");
    let images = pane.inline_images.lock();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].kitty.unwrap().source_px, (4, 2));
    assert_eq!(&images[0].bgra[..4], &[7, 8, 9, 255]);
    assert!(path.is_file() && link.is_symlink());
}

/// Raw ranges are byte-exact. S=0 reads from O to EOF; neither mode consumes the file.
#[cfg(unix)]
#[test]
fn kitty_file_raw_reads_the_requested_bytes() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("raw image");
    std::fs::write(&path, [0, 10, 20, 30, 40, 50, 60]).unwrap();
    for (range, expected) in [("O=1,S=3", [30, 20, 10, 255]), ("S=0,O=4", [60, 50, 40, 255])] {
        let (pane, handles) = pane_and_worker_handles();
        let wire = file_wire(&format!("t=f,f=24,s=1,v=1,{range}"), &path);
        assert_eq!(run(&handles, wire.as_bytes()), b"\x1b_Gi=31;OK\x1b\\");
        assert_eq!(&*pane.inline_images.lock()[0].bgra, &expected);
        assert!(path.is_file());
    }
}

/// Query validation stores nothing and must answer before a DA1 later in the same read.
#[cfg(unix)]
#[test]
fn kitty_file_query_reply_precedes_da1() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("probe.png");
    std::fs::write(&path, png()).unwrap();
    let (pane, handles) = pane_and_worker_handles();
    let wire = file_wire("a=q,t=f,f=100", &path) + "\x1b[c";
    assert_eq!(run(&handles, wire.as_bytes()), b"\x1b_Gi=31;OK\x1b\\\x1b[?62;4c");
    assert!(pane.inline_images.lock().is_empty());
    assert!(path.exists());
}

/// A bounded slice of a large file is valid, but short reads and ranges above 16 MiB fail closed.
#[cfg(unix)]
#[test]
fn kitty_file_short_and_oversized_reads_are_ebadf() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("range");
    std::fs::write(&path, [1, 2, 3]).unwrap();
    assert_bad_file("t=f,f=24,s=1,v=1,O=1,S=3", &path);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    for range in ["S=0", "S=16777217"] {
        assert_bad_file(&format!("t=f,f=24,s=1,v=1,{range}"), &path);
    }
    let (_pane, handles) = pane_and_worker_handles();
    let wire = file_wire("t=f,f=24,s=1,v=1,S=3", &path);
    assert_eq!(run(&handles, wire.as_bytes()), b"\x1b_Gi=31;OK\x1b\\");
}

/// Reject malformed encodings, path traversal and nonregular objects without exposing the path.
#[cfg(unix)]
#[test]
fn kitty_file_invalid_paths_share_one_error() {
    use std::os::unix::ffi::OsStrExt;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    std::fs::write(root.join("pixel"), [1, 2, 3]).unwrap();
    std::fs::create_dir(root.join("nested")).unwrap();
    let alias = root.join("alias");
    std::os::unix::fs::symlink("/dev/null", &alias).unwrap();
    let invalid = root.join(std::ffi::OsStr::from_bytes(b"\xff"));
    // Linux can hold this name; macOS rejects it at creation. Both receive the same wire bytes.
    #[cfg(target_os = "linux")]
    std::fs::write(&invalid, [1, 2, 3]).unwrap();
    for path in [
        root.to_owned(),
        root.join("missing"),
        root.join("./pixel"),
        root.join("nested/../pixel"),
        root.join("pixel\0suffix"),
        invalid,
        alias,
        "relative".into(),
        "/dev/null".into(),
        format!("/{}", "a".repeat(4096)).into(),
    ] {
        assert_bad_file("t=f,f=24,s=1,v=1", &path);
    }
    let (_pane, handles) = pane_and_worker_handles();
    let reply = run(&handles, b"\x1b_Gi=31,t=f,f=100;!not-base64!\x1b\\");
    assert_eq!(reply, b"\x1b_Gi=31;EBADF:Failed to read image file\x1b\\");
}

/// No writer opens this pipe. File admission must reject it rather than blocking the VT worker.
#[cfg(unix)]
#[test]
fn kitty_fifo_is_rejected_without_a_writer() {
    use std::os::unix::ffi::OsStrExt;
    let scratch = tempfile::tempdir().unwrap();
    let pipe = scratch.path().join("pipe");
    let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    let result =
        // SAFETY: name is a live NUL-terminated path; mkfifo does not retain the pointer.
        unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
    assert_eq!(result, 0);
    assert_bad_file("t=f,f=100", &pipe);
}

/// A procfs entry is not an image even when its stat mode describes a regular file.
#[cfg(target_os = "linux")]
#[test]
fn kitty_procfs_file_is_refused() {
    assert_bad_file("t=f,f=100", Path::new("/proc/self/environ"));
}

/// A temporary image is consumed once after opening, including on a query or decoder failure.
#[cfg(unix)]
#[test]
fn kitty_temp_consumes_success_failure_and_query() {
    for (action, valid) in [("T", true), ("q", true), ("T", false)] {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("tty-graphics-protocol-payload");
        std::fs::write(&path, if valid { png() } else { vec![0, 1] }).unwrap();
        let (pane, handles) = pane_and_worker_handles();
        let wire = file_wire(&format!("a={action},t=t,f=100"), &path);
        let reply = run(&handles, wire.as_bytes());
        assert!(!path.try_exists().unwrap(), "a={action}, valid={valid}");
        let message = if valid { "OK" } else { "EBADPNG:cannot decode" };
        assert_eq!(reply, format!("\x1b_Gi=31;{message}\x1b\\").as_bytes());
        assert_eq!(pane.inline_images.lock().len(), usize::from(valid && action == "T"));
    }
}

/// Invalid names never grant deletion authority, even if the input spelling contains the marker.
#[cfg(unix)]
#[test]
fn kitty_temp_requires_marker_on_canonical_path_and_no_leaf_symlink() {
    use std::os::unix::fs::symlink;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let marked = root.join("tty-graphics-protocol-good");
    let plain = root.join("plain");
    let alias = root.join("tty-graphics-protocol-link");
    let parent = root.join("tty-graphics-protocol-alias");
    std::fs::write(&marked, png()).unwrap();
    std::fs::write(&plain, png()).unwrap();
    symlink(&marked, &alias).unwrap();
    symlink(root, &parent).unwrap();
    std::fs::create_dir(root.join("nested")).unwrap();
    for path in [
        alias.clone(),
        root.join("nested/../tty-graphics-protocol-good"),
        parent.join("plain"),
        plain.clone(),
    ] {
        assert_bad_file("t=t,f=100", &path);
        assert!(marked.is_file() && plain.is_file() && alias.is_symlink() && parent.is_symlink());
    }
}

/// macOS resolves the system /tmp alias beneath /private; compare canonical paths on both sides.
#[cfg(target_os = "macos")]
#[test]
fn kitty_temp_accepts_macos_tmp_alias() {
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let path = scratch.path().join("tty-graphics-protocol-image");
    std::fs::write(&path, png()).unwrap();
    let (_pane, handles) = pane_and_worker_handles();
    assert_eq!(run(&handles, file_wire("a=q,t=t,f=100", &path).as_bytes()), b"\x1b_Gi=31;OK\x1b\\");
    assert!(!path.try_exists().unwrap());
}

/// On Linux the shared memory directory exception applies to temporary files only.
#[cfg(target_os = "linux")]
#[test]
fn kitty_shm_directory_only_accepts_marked_temp_files() {
    let scratch = tempfile::tempdir_in("/dev/shm").unwrap();
    let path = scratch.path().join("tty-graphics-protocol-pixel");
    std::fs::write(&path, png()).unwrap();
    assert_bad_file("t=f,f=100", &path);
    assert!(path.is_file());
    let (_pane, handles) = pane_and_worker_handles();
    assert_eq!(run(&handles, file_wire("a=q,t=t,f=100", &path).as_bytes()), b"\x1b_Gi=31;OK\x1b\\");
    assert!(!path.try_exists().unwrap());
}

/// Invoke the production read and unlink path with private roots and a deterministic swap.
#[cfg(unix)]
fn read_temporary(path: &Path, root: &Path, after_read: impl FnOnce()) -> std::io::Result<Vec<u8>> {
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(path.as_os_str().as_encoded_bytes());
    let command = KittyCommand::parse(b"a=q,t=t,f=100,i=31").unwrap();
    read_with_roots(encoded.as_bytes(), &command, &[root.to_owned()], after_read)
}

/// A sibling with the same string prefix is outside the allowed component. Both paths are
/// private, so even a broken boundary check cannot touch a non-fixture file.
#[cfg(unix)]
#[test]
fn kitty_temp_refuses_sibling_outside_root_and_keeps_it() {
    let scratch = tempfile::tempdir().unwrap();
    let allowed = scratch.path().join("tmp");
    let sibling = scratch.path().join("tmp-other");
    std::fs::create_dir(&allowed).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    let path = sibling.join("tty-graphics-protocol-pixel");
    std::fs::write(&path, png()).unwrap();
    let error = read_temporary(&path, &allowed, || panic!("outside file read")).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(&path).unwrap(), png());
}

/// Replace the name after the read. The decoded bytes belong to the original file, but the
/// replacement's device/inode pair has no permission to be deleted.
#[cfg(unix)]
#[test]
fn kitty_temp_keeps_a_replacement_at_unlink() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("tty-graphics-protocol-pixel");
    let replacement = scratch.path().join("replacement");
    std::fs::write(&path, png()).unwrap();
    std::fs::write(&replacement, b"keep").unwrap();
    let bytes =
        read_temporary(&path, scratch.path(), || std::fs::rename(&replacement, &path).unwrap())
            .unwrap();
    assert_eq!(bytes, png());
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
}

/// A failed read of an opened temporary file still consumes that name; the range error is not a PNG error.
#[cfg(unix)]
#[test]
fn kitty_temp_short_read_consumes_only_the_opened_file() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("tty-graphics-protocol-short");
    std::fs::write(&path, [1, 2]).unwrap();
    assert_bad_file("t=t,f=24,s=1,v=1,S=3", &path);
    assert!(!path.try_exists().unwrap());
}

/// A private name must appear neither in the wire error nor in trace-level diagnostics.
#[cfg(unix)]
#[test]
fn kitty_file_errors_do_not_log_paths() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("private-kitty-fixture");
    let wire = file_wire("t=f,f=100", &path);
    let (_pane, handles) = pane_and_worker_handles();
    let log = scratch.path().join("trace.log");
    let sink = std::fs::File::create(&log).unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .without_time()
        .with_ansi(false)
        .with_writer(sink)
        .finish();
    let reply = sonicterm_logging::test_capture::with_default(subscriber, || {
        tracing::warn!("capture enabled");
        run(&handles, wire.as_bytes())
    });
    let output = std::fs::read_to_string(log).unwrap();
    assert!(output.contains("capture enabled"));
    assert!(!output.contains("private-kitty-fixture"));
    assert!(!output.contains(
        &base64::engine::general_purpose::STANDARD.encode(path.as_os_str().as_encoded_bytes())
    ));
    assert_eq!(reply, b"\x1b_Gi=31;EBADF:Failed to read image file\x1b\\");
}

#[cfg(target_os = "linux")]
use crate::app::media::filesystem_allowed;
#[cfg(unix)]
use crate::app::media::{file_location_allowed, open_canonical, read_with_roots};

/// Root checks operate on components, including the sole temporary-file exception under /dev.
#[cfg(unix)]
#[test]
fn kitty_file_canonical_root_boundaries() {
    for prefix in ["/proc", "/sys", "/dev", "/run"] {
        for temporary in [true, false] {
            let file = Path::new(prefix).join("tty-graphics-protocol-image");
            assert!(!file_location_allowed(&file, temporary));
        }
        let sibling = format!("{prefix}-other/image");
        assert!(file_location_allowed(Path::new(&sibling), false));
    }
    let shared = Path::new("/dev/shm/tty-graphics-protocol-image");
    assert!(!file_location_allowed(shared, false));
    assert!(file_location_allowed(shared, true));
    let sibling = Path::new("/dev/shm-other/tty-graphics-protocol-image");
    assert!(!file_location_allowed(sibling, true));
}

/// A mount outside the denied path prefixes still has to pass the opened descriptor's filesystem check.
#[cfg(target_os = "linux")]
#[test]
fn kitty_linux_special_filesystems_are_refused_at_other_mount_points() {
    for magic in [
        libc::PROC_SUPER_MAGIC,
        libc::SYSFS_MAGIC,
        libc::CGROUP_SUPER_MAGIC,
        libc::CGROUP2_SUPER_MAGIC,
        libc::DEBUGFS_MAGIC,
        libc::SECURITYFS_MAGIC,
        libc::TRACEFS_MAGIC,
        libc::DEVPTS_SUPER_MAGIC,
    ] {
        assert!(!filesystem_allowed(magic as u64), "{magic:#x}");
    }
    assert!(filesystem_allowed(libc::TMPFS_MAGIC as u64));
    assert!(filesystem_allowed(libc::EXT4_SUPER_MAGIC as u64));
}

/// A downscaled file PNG must keep its own transmitted dimensions, never bytes from the path.
#[cfg(unix)]
#[test]
fn kitty_file_downscale_keeps_materialized_png_dimensions() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("wide.png");
    image::RgbaImage::from_pixel(2048, 2, image::Rgba([10, 20, 30, 255])).save(&path).unwrap();
    let (pane, handles) = pane_and_worker_handles();
    let wire = file_wire("a=T,t=f,f=100,x=1024,w=32,h=2", &path);
    pane.parser.lock().set_cell_pixel_size(8.0, 2.0);
    assert_eq!(run(&handles, wire.as_bytes()), b"\x1b_Gi=31;OK\x1b\\");
    assert_eq!(pane.parser.lock().grid().cursor.col, 4);
    let images = pane.inline_images.lock();
    assert_eq!((images[0].width, images[0].height), (1024, 1));
    assert_eq!(images[0].kitty.unwrap().source_px, (2048, 2));
}

/// A regular file opens read-only and nonblocking. Swapping the resolved leaf for a link
/// must fail at open, even when that link points to the very same regular file.
#[cfg(unix)]
#[test]
fn kitty_file_open_refuses_symlink_swapped_after_realpath() {
    use std::os::fd::AsRawFd;
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("source");
    std::fs::write(&path, png()).unwrap();
    let canonical = path.canonicalize().unwrap();
    let file = open_canonical(&canonical).unwrap();
    let (flags, descriptor) =
        // SAFETY: file owns this descriptor; F_GETFL and F_GETFD take no third argument.
        unsafe {
        (libc::fcntl(file.as_raw_fd(), libc::F_GETFL), libc::fcntl(file.as_raw_fd(), libc::F_GETFD))
    };
    assert!(flags >= 0 && descriptor >= 0);
    assert_eq!(flags & libc::O_ACCMODE, libc::O_RDONLY);
    assert_ne!(flags & libc::O_NONBLOCK, 0);
    assert_ne!(descriptor & libc::FD_CLOEXEC, 0);
    let saved = scratch.path().join("held");
    std::fs::rename(&path, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &path).unwrap();
    let error = open_canonical(&canonical).unwrap_err();
    assert!(matches!(error.raw_os_error(), Some(libc::ELOOP | libc::EBADF)));
}
