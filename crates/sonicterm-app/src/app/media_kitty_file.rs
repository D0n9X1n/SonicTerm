//! File-backed kitty images. Never propagate a path or an OS error to logs or the PTY.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use base64::Engine;
use sonicterm_vt::vt::{KittyCommand, KittyMedium, MAX_MEDIA_PAYLOAD_BYTES};

/// Only ordinary files outside system trees are candidates. /dev/shm also needs temporary custody.
pub(in crate::app) fn file_location_allowed(path: &Path, temporary: bool) -> bool {
    if temporary && path.starts_with("/dev/shm") {
        // When: temporary names in /dev/shm pass the separate root and marker checks, allow this subtree.
        return true;
    }
    !["/proc", "/sys", "/dev", "/run"].iter().any(|prefix| path.starts_with(prefix))
}

/// Linux devtmpfs shares TMPFS_MAGIC with ordinary tmpfs. The /dev path and regular-file
/// checks cover devices without excluding tmpfs-backed temporary directories.
#[cfg(target_os = "linux")]
pub(in crate::app) fn filesystem_allowed(magic: u64) -> bool {
    ![
        libc::PROC_SUPER_MAGIC,
        libc::SYSFS_MAGIC,
        libc::CGROUP_SUPER_MAGIC,
        libc::CGROUP2_SUPER_MAGIC,
        libc::DEBUGFS_MAGIC,
        libc::SECURITYFS_MAGIC,
        libc::TRACEFS_MAGIC,
        libc::DEVPTS_SUPER_MAGIC,
    ]
    .iter()
    .any(|denied| *denied as u64 == magic)
}

/// Do not follow a swapped leaf or block on a pipe before inspecting the descriptor.
pub(in crate::app) fn open_canonical(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)
}

fn same_file(path: &Path, opened: &Metadata) -> bool {
    fs::symlink_metadata(path).is_ok_and(|current| {
        current.is_file() && current.dev() == opened.dev() && current.ino() == opened.ino()
    })
}

#[cfg(target_os = "linux")]
fn check_filesystem(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: file owns the live fd and info has writable space for one statfs, read only on success.
    unsafe {
        if libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) != 0 {
            // When: fstatfs cannot classify the opened file, refuse the read.
            return Err(io::Error::last_os_error());
        }
        if !filesystem_allowed(info.assume_init().f_type as u64) {
            // When: filesystem_allowed rejects this mount, its apparent regular files are not image sources.
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

fn read_range(mut file: &File, command: &KittyCommand, length: u64) -> io::Result<Vec<u8>> {
    let offset = u64::from(command.offset);
    let remaining = length.checked_sub(offset).ok_or(io::ErrorKind::UnexpectedEof)?;
    let size = if command.size == 0 {
        remaining
    } else {
        // When: size is specified, trailing bytes outside that exact range are not image data.
        u64::from(command.size)
    };
    if size > remaining || size > MAX_MEDIA_PAYLOAD_BYTES as u64 {
        // When: size exceeds the file or the byte budget, reject rather than decoding a prefix.
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; size as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Read under the supplied canonicalizable roots. The post-read hook lets tests replace a name before unlink.
pub(in crate::app) fn read_with_roots(
    encoded: &[u8],
    command: &KittyCommand,
    roots: &[PathBuf],
    after_read: impl FnOnce(),
) -> io::Result<Vec<u8>> {
    const MAX_PATH_BYTES: usize = 4096;
    if encoded.len() > MAX_PATH_BYTES.div_ceil(3) * 4 {
        // When: encoded cannot fit the path limit, avoid allocating a decoded staging-sized vector.
        return Err(io::ErrorKind::InvalidData.into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let name = std::str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    let given = Path::new(name);
    if bytes.len() > MAX_PATH_BYTES
        || !given.is_absolute()
        || bytes.contains(&0)
        || name.split('/').any(|part| matches!(part, "." | ".."))
    {
        // When: name is malformed or contains traversal, reject before path normalization can erase evidence.
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let temporary = command.medium == KittyMedium::TempFile;
    let original = temporary.then(|| fs::symlink_metadata(given)).transpose()?;
    if original.as_ref().is_some_and(|entry| !entry.is_file()) {
        // When: original is not a regular file, a temporary leaf cannot grant deletion rights.
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let path = given.canonicalize()?;
    if !file_location_allowed(&path, temporary)
        || (temporary
            && (!path
                .as_os_str()
                .as_encoded_bytes()
                .windows(b"tty-graphics-protocol".len())
                .any(|window| window == b"tty-graphics-protocol")
                || !roots
                    .iter()
                    .any(|root| root.canonicalize().is_ok_and(|root| path.starts_with(root)))))
    {
        // When: path is disallowed or temporary custody is unproven, neither open nor unlink it.
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = open_canonical(&path)?;
    let opened = file.metadata()?;
    if !opened.is_file()
        || !same_file(&path, &opened)
        || original
            .as_ref()
            .is_some_and(|entry| entry.dev() != opened.dev() || entry.ino() != opened.ino())
    {
        // When: opened is not the authorized regular file, a name swap must not redirect the read.
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(target_os = "linux")]
    check_filesystem(&file)?;
    // Hold the descriptor across the final identity check so its inode cannot be recycled.
    let result = read_range(&file, command, opened.len());
    if temporary {
        after_read();
        if same_file(&path, &opened) {
            match fs::remove_file(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    // When: error is NotFound, someone else removed the file after the check; the image was already read.
                }
                other => other?,
            }
        }
    }
    result
}

pub(super) fn read_image(encoded: &[u8], command: &KittyCommand) -> io::Result<Vec<u8>> {
    let roots = [std::env::temp_dir(), "/tmp".into(), "/var/tmp".into(), "/dev/shm".into()];
    read_with_roots(encoded, command, &roots, || {})
}
