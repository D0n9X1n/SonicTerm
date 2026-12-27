//! One shared, immutable buffer per generation of a font file whose faces keep tables whole.
//!
//! A FreeType face opened on a callback stream copies every frame it extracts:
//! `FT_Stream_EnterFrame` allocates and reads when the stream has a `read`
//! callback. Most tables are read in small frames and dropped, but
//! `tt_face_load_svg` and `tt_face_load_colr` extract the whole `SVG `, `COLR`
//! and `CPAL` tables and keep them for the face's life, so each face on a colour
//! font would hold its own copy. FreeType's HVF driver does the same with the
//! `hvgl` outline table, which every face of Apple's `PingFangUI.ttc` shares, so a
//! traversal of its faces would copy the table once for each. A memory stream (`read: None`) makes the same call point into
//! `base` instead.
//!
//! Only a face whose table directory lists `SVG `, `COLR` or `hvgl` is opened on
//! this cache's shared buffer, by FreeType and HarfBuzz alike. Every other font
//! keeps the callback stream and the per-blob read: holding every font file
//! whole, ordinary CJK collections included, cost more than the tables it saved.
//! The directory is read with a bounded read of the header and table records; a
//! malformed or unreadable one counts as no whole-kept table.
//!
//! On macOS and Windows a large file is mapped instead of read, so its pages are the system's to
//! drop. macOS maps a font on the read-only system volume directly, and any other through a private
//! clone that nothing else can change. Windows maps an installed font through a handle that refuses
//! every writer. A smaller file, and every file elsewhere, is read into memory once. A HarfBuzz blob
//! needs a whole font, so it uses the shared buffer whatever tables the font has.
//!
//! The cache holds only `Weak` references, so the buffer lives exactly as long
//! as some face or blob uses it. Faces are not shared; only bytes are.
//!
//! A generation is the canonical path plus length and modification time, and on
//! Unix the device and inode. Windows uses path, length and modification time:
//! its file index is not available through stable `std`. A file replaced or
//! rewritten on disk is a new generation and gets a fresh buffer; faces already
//! open keep the bytes they opened. Bytes read while the open file's generation
//! changed go to that caller alone and are never published.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::SystemTime;

use anyhow::Context;

use crate::locator::FontDataSource;

/// The bytes of one font file, in memory or mapped from a file nothing can change.
#[derive(Debug)]
pub enum FontBuffer {
    /// Bytes this process owns.
    Heap(Box<[u8]>),
    /// Pages of the file, which the kernel reads and drops as needed.
    #[cfg(target_os = "macos")]
    Mapped(memmap2::Mmap),
    /// The same, with the open file that keeps every writer out until the mapping is gone.
    #[cfg(windows)]
    Mapped(memmap2::Mmap, File),
}

impl std::ops::Deref for FontBuffer {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // When: the variant only names where the bytes are; readers see one slice.
        match self {
            Self::Heap(bytes) => bytes,
            #[cfg(target_os = "macos")]
            Self::Mapped(bytes) => bytes,
            #[cfg(windows)]
            Self::Mapped(bytes, _) => bytes,
        }
    }
}

impl From<Vec<u8>> for FontBuffer {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Heap(bytes.into_boxed_slice())
    }
}

/// The bytes of one font file generation, shared by every stream and blob opened on it.
pub type FontBytes = Arc<FontBuffer>;

/// Map the font open as `file` when its pages cannot change afterwards. That holds on a volume
/// mounted read-only, such as the system's own. Any other font may be rewritten or truncated by its
/// owner while a face reads it, so a private copy-on-write clone is mapped instead, which costs no
/// space and dies with the mapping. Where a font's path leads says nothing: writable files have
/// paths under `/System` too.
#[cfg(target_os = "macos")]
fn map_unchanging(file: &File, _path: &Path) -> Option<FontBuffer> {
    let clone;
    let source = if on_read_only_volume(file) {
        file
    } else {
        // When: on_read_only_volume is false, only a clone of the contents is known to stay as it is.
        clone = private_clone(file)?;
        &clone
    };
    // SAFETY: nothing can write a file on a read-only volume, and no one else can open the unlinked
    // clone, so the mapped bytes stay as they are for the life of the mapping.
    unsafe { memmap2::Mmap::map(source) }.ok().map(FontBuffer::Mapped)
}

/// Whether the volume that holds the open `file` is mounted read-only.
#[cfg(target_os = "macos")]
fn on_read_only_volume(file: &File) -> bool {
    use std::os::fd::AsRawFd;
    let mut volume = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let status =
        // SAFETY: `file` is open for this call and `volume` has room for the one struct it fills.
        unsafe { libc::fstatfs(file.as_raw_fd(), volume.as_mut_ptr()) };
    if status != 0 {
        // When: `status` reports failure, nothing is known about the volume.
        return false;
    }
    let volume = {
        // SAFETY: the successful `fstatfs` filled `volume`.
        unsafe { volume.assume_init() }
    };
    volume.f_flags & libc::MNT_RDONLY as u32 != 0
}

/// A copy-on-write clone of `file` that no path names. `None` when the file system of the temporary
/// folder cannot clone it, as on another volume; the caller then reads the font into memory.
// Ordering: Relaxed suffices for NEXT; it only makes the names of concurrent clones differ.
#[cfg(target_os = "macos")]
fn private_clone(file: &File) -> Option<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("sonicterm-font-{}-{serial}", std::process::id());
    let target = std::env::temp_dir().join(name);
    let target_text = std::ffi::CString::new(target.as_os_str().as_bytes()).ok()?;
    let status =
        // SAFETY: `file` is open for this call and `target_text` is a NUL-terminated path; the call fails
        // rather than follow or replace anything already at that path.
        unsafe { libc::fclonefileat(file.as_raw_fd(), libc::AT_FDCWD, target_text.as_ptr(), 0) };
    if status != 0 {
        // When: `status` reports failure, nothing was created.
        return None;
    }
    let clone = File::open(&target);
    // The open handle keeps the clone alive; without a name it cannot be changed or left behind.
    let removed = std::fs::remove_file(&target);
    clone.ok().filter(|_| removed.is_ok())
}

/// Map an installed font. Any other font belongs to a program that may want to rewrite it, or is on a disk
/// that can go away, and a page that cannot be read any more would end the process; those are read.
#[cfg(windows)]
fn map_unchanging(file: &File, path: &Path) -> Option<FontBuffer> {
    is_installed_font(path).then(|| map_guarded(file, path)).flatten()
}

/// Whether `path` leads into one of the two folders Windows installs fonts in, on the system's own disk.
#[cfg(windows)]
fn is_installed_font(path: &Path) -> bool {
    let folder = |variable: &str, below: &str| {
        let root = std::fs::canonicalize(std::env::var_os(variable)?).ok()?;
        std::fs::canonicalize(root.join(below)).ok()
    };
    let (Ok(font), Some(system)) = (std::fs::canonicalize(path), folder("SystemRoot", "Fonts"))
    else {
        // When: `font` or `system` cannot be resolved, nothing is known about where the bytes are.
        return false;
    };
    // The first component names the disk.
    font.components().next() == system.components().next()
        && (font.starts_with(&system)
            || folder("LOCALAPPDATA", r"Microsoft\Windows\Fonts")
                .is_some_and(|user| font.starts_with(user)))
}

/// Map the font at `path`, which `file` has open, when its pages cannot change afterwards. The handle the
/// mapping keeps is refused while a writer has the file open, and refuses every later writer. It still lets
/// the file be renamed or deleted, which changes no byte. `None` when that fails.
#[cfg(windows)]
fn map_guarded(file: &File, path: &Path) -> Option<FontBuffer> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_DELETE: u32 = 4;
    let sharing = FILE_SHARE_READ | FILE_SHARE_DELETE;
    let guarded = File::options().read(true).share_mode(sharing).open(path).ok()?;
    let same = Generation::of(&guarded.metadata().ok()?) == Generation::of(&file.metadata().ok()?);
    if !same {
        // When: `same` is false, the path names another file by now, which has its own buffer.
        return None;
    }
    let mapping =
        // SAFETY: `guarded` lives as long as the mapping and keeps every writer out, and Windows does not
        // truncate or delete a mapped file, so the mapped bytes stay as they are.
        unsafe { memmap2::Mmap::map(&guarded) };
    Some(FontBuffer::Mapped(mapping.ok()?, guarded))
}

/// Other platforms read the font into memory.
#[cfg(not(any(target_os = "macos", windows)))]
fn map_unchanging(_file: &File, _path: &Path) -> Option<FontBuffer> {
    None
}

/// What identifies one generation of a file's contents, read from an open handle's metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Generation {
    len: u64,
    modified: Option<SystemTime>,
    file_id: Option<(u64, u64)>,
}

impl Generation {
    /// The generation `meta` describes.
    fn of(meta: &Metadata) -> Self {
        Self { len: meta.len(), modified: meta.modified().ok(), file_id: file_id(meta) }
    }
}

/// Identity of one generation of a font file: its canonical path and contents generation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FileKey {
    path: PathBuf,
    generation: Generation,
}

impl FileKey {
    /// The key for `path` as `meta` describes it now.
    fn new(path: &Path, meta: &Metadata) -> Self {
        Self {
            path: std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
            generation: Generation::of(meta),
        }
    }
}

/// Device and inode on Unix.
#[cfg(unix)]
fn file_id(meta: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

/// No stable file index elsewhere; path, length and modification time identify the file.
#[cfg(not(unix))]
fn file_id(_meta: &Metadata) -> Option<(u64, u64)> {
    None
}

/// A smaller font is read into memory: a mapping and its clone would save less than they cost.
const MIN_MAPPED_BYTES: u64 = 1024 * 1024;

/// One cache slot: its own lock serializes a miss on that file, so one buffer is published.
type Slot = Arc<Mutex<Weak<FontBuffer>>>;

/// Every file generation with a live buffer, or with a load in progress.
static CACHE: LazyLock<Mutex<HashMap<FileKey, Slot>>> = LazyLock::new(Default::default);

/// The shared bytes of the font file at `path`, reading it only when no face or blob holds them.
///
/// `max_len` and `library` keep each caller's size limit and error text: a file longer than
/// `max_len`, before or during the read, fails with "`<path>` is too large to pass to
/// `<library>`! (len=…)". Open, metadata and not-a-file failures carry the same context they did
/// before sharing. Concurrent misses on one file read it once: the map lock only finds or creates
/// the file's slot, and the read runs under that slot's own lock, so other files never wait for it.
pub(crate) fn shared_file_bytes(
    path: &Path,
    max_len: usize,
    library: &str,
) -> anyhow::Result<FontBytes> {
    shared_file_bytes_with(path, max_len, library, read_bounded)
}

/// Read at most `limit` bytes of `file` from its current position, appending them to `data`.
fn read_bounded(file: &mut File, data: &mut Vec<u8>, limit: u64) -> std::io::Result<usize> {
    file.by_ref().take(limit).read_to_end(data)
}

/// [`shared_file_bytes`] with the read step injected, so a test can change the file mid-read.
///
/// The generation is taken from the open handle's metadata, not a path stat, so it describes the
/// file actually read. A cached buffer is returned only while the handle still matches the key
/// after the slot lock is held; bytes are published only when the handle's generation is the same
/// before and after the read. Otherwise the bytes go to this caller alone, unshared, so no other
/// caller receives changed or mixed bytes under the key. A same-length rewrite that keeps the
/// modification time (and on Unix the inode) is indistinguishable from no change.
// Lock order: `CACHE` map guard, then released; then the per-file `slot` lock alone.
fn shared_file_bytes_with(
    path: &Path,
    max_len: usize,
    library: &str,
    read: impl FnOnce(&mut File, &mut Vec<u8>, u64) -> std::io::Result<usize>,
) -> anyhow::Result<FontBytes> {
    let mut file = File::open(path).with_context(|| format!("opening file {}", path.display()))?;
    let meta =
        file.metadata().with_context(|| format!("querying metadata for {}", path.display()))?;
    if !meta.is_file() {
        // A path that is not a regular file has no font bytes to share.
        anyhow::bail!("{} is not a file", path.display());
    }
    if usize::try_from(meta.len()).map_or(true, |len| len > max_len) {
        // A file longer than the caller's `max_len` is refused before reading or caching.
        anyhow::bail!("{} is too large to pass to {library}! (len={})", path.display(), meta.len());
    }
    let key = FileKey::new(path, &meta);
    let slot = {
        let mut map = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        prune(&mut map);
        Arc::clone(map.entry(key.clone()).or_default())
    };
    let mut held = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let current = |file: &File| file.metadata().ok().map(|meta| Generation::of(&meta));
    // A waiter whose file changed while it waited for the slot no longer matches the key.
    let matches_key = current(&file).as_ref() == Some(&key.generation);
    if let Some(bytes) = held.upgrade().filter(|_| matches_key) {
        // When: `held` upgrades and `matches_key`, a face or blob holds this generation; share it.
        return Ok(bytes);
    }
    let unchanged_since = |file: &File| current(file).as_ref() == Some(&key.generation);
    let mapped = (matches_key && meta.len() >= MIN_MAPPED_BYTES)
        .then(|| map_unchanging(&file, path))
        .flatten()
        .filter(|_| unchanged_since(&file));
    if let Some(mapped) = mapped {
        // When: `mapped` holds this generation, its pages cost memory only while they are read.
        let bytes: FontBytes = Arc::new(mapped);
        *held = Arc::downgrade(&bytes);
        return Ok(bytes);
    }
    // One byte past `max_len` is enough to tell that the file grew beyond it during the read.
    let limit = u64::try_from(max_len).unwrap_or(u64::MAX).saturating_add(1);
    let mut data = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    read(&mut file, &mut data, limit)
        .with_context(|| format!("reading font file {}", path.display()))?;
    if data.len() > max_len {
        // More than `max_len` bytes means the file grew during the read; refuse it as too large.
        let len = file.metadata().map_or(data.len() as u64, |meta| meta.len());
        anyhow::bail!("{} is too large to pass to {library}! (len={len})", path.display());
    }
    let unchanged = matches_key && current(&file).as_ref() == Some(&key.generation);
    let bytes: FontBytes = Arc::new(data.into());
    if unchanged {
        // Only bytes read while the handle kept this key's generation are published.
        *held = Arc::downgrade(&bytes);
    }
    Ok(bytes)
}

/// Drop slots whose buffer is gone and that no load is using.
///
/// A slot is cloned only under the map lock, so a strong count of one means no thread holds it.
fn prune(map: &mut HashMap<FileKey, Slot>) {
    map.retain(|_, slot| {
        Arc::strong_count(slot) > 1 || slot.try_lock().map_or(true, |weak| weak.strong_count() > 0)
    });
}

/// Largest colour font any wrapper shares; each wrapper checks its own narrower limit too.
const ANY_LIBRARY_MAX_LEN: usize = u32::MAX as usize;

/// Tables FreeType extracts whole and keeps for the face's life: the colour tables (`CPAL` loads
/// with `COLR`) and the HVF driver's `hvgl` outlines, which every face of a collection shares.
const WHOLE_KEPT_TABLE_TAGS: [[u8; 4]; 3] = [*b"SVG ", *b"COLR", *b"hvgl"];

/// Most table records read from one face's directory; real fonts list a few dozen.
const MAX_TABLE_RECORDS: u16 = 256;

/// `sfntVersion` values of a single TrueType, CFF, Apple TrueType or Type 1 sfnt face.
const SFNT_VERSIONS: [[u8; 4]; 4] = [[0, 1, 0, 0], *b"OTTO", *b"true", *b"typ1"];

/// Whether face `face_index` of the sfnt font in `reader` lists an `SVG `, `COLR` or `hvgl` table.
///
/// Reads only the collection header (for a `ttcf` file), the 12-byte offset table and at most
/// [`MAX_TABLE_RECORDS`] 16-byte table records. Any read failure, an unknown `sfntVersion`, a
/// face index outside the collection or a non-zero index into a single face yields `false`.
fn face_lists_whole_kept_table(reader: &mut (impl Read + Seek), face_index: u32) -> bool {
    directory_lists_whole_kept_table(reader, face_index).unwrap_or(false)
}

/// [`face_lists_whole_kept_table`] with read failures as `Err`, so `?` keeps it flat.
fn directory_lists_whole_kept_table(
    reader: &mut (impl Read + Seek),
    face_index: u32,
) -> std::io::Result<bool> {
    let mut tag = [0u8; 4];
    reader.seek(SeekFrom::Start(0))?;
    reader.read_exact(&mut tag)?;
    let face_offset = if &tag == b"ttcf" {
        // When: `tag` is `ttcf`, find the requested face's offset table in the collection header.
        let mut header = [0u8; 8];
        reader.read_exact(&mut header)?;
        let face_count = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        if face_index >= face_count {
            // When: `face_index` is not below `face_count`, the collection has no such face.
            return Ok(false);
        }
        let mut offset = [0u8; 4];
        reader.seek(SeekFrom::Start(12 + 4 * u64::from(face_index)))?;
        reader.read_exact(&mut offset)?;
        let face_offset = u64::from(u32::from_be_bytes(offset));
        reader.seek(SeekFrom::Start(face_offset))?;
        reader.read_exact(&mut tag)?;
        face_offset
    } else if face_index != 0 {
        // When: `face_index` is non-zero for a single-face file, FreeType would reject it too.
        return Ok(false);
    } else {
        // When: `tag` is not `ttcf` and `face_index` is 0, the directory starts the file.
        0
    };
    if !SFNT_VERSIONS.contains(&tag) {
        // When: `tag` is no known `sfntVersion`, the directory is not one this parser reads.
        return Ok(false);
    }
    let mut counts = [0u8; 8];
    reader.seek(SeekFrom::Start(face_offset + 4))?;
    reader.read_exact(&mut counts)?;
    let table_count = u16::from_be_bytes([counts[0], counts[1]]);
    if table_count > MAX_TABLE_RECORDS {
        // When: `table_count` exceeds `MAX_TABLE_RECORDS`, treat the directory as malformed.
        return Ok(false);
    }
    let mut records = vec![0u8; usize::from(table_count) * 16];
    reader.read_exact(&mut records)?;
    // Each 16-byte record starts with its 4-byte tag; `read_exact` filled whole records only.
    let (records, _) = records.as_chunks::<16>();
    Ok(records
        .iter()
        .any(|record| WHOLE_KEPT_TABLE_TAGS.iter().any(|colour_tag| record[..4] == colour_tag[..])))
}

/// Whether face `face_index` of the font file at `path` lists an `SVG `, `COLR` or `hvgl` table.
///
/// An unreadable file or malformed directory counts as `false`: the caller then opens the face
/// exactly as it would any other font, and that open reports the real error.
fn file_face_lists_whole_kept_table(path: &Path, face_index: u32) -> bool {
    File::open(path).is_ok_and(|mut file| face_lists_whole_kept_table(&mut file, face_index))
}

/// The source to open face `face_index` of `source` from: the shared bytes of a face that keeps a
/// table whole, else `source` itself.
///
/// An on-disk face that lists an `SVG `, `COLR` or `hvgl` table becomes a `Memory` source over the
/// file's shared buffer, so every FreeType face and HarfBuzz blob on it shares one copy of those
/// tables, and anything built later from the result reads the same generation even when the file
/// is replaced or deleted on disk. `face_index` holds the face in its low 16 bits, as FreeType and
/// HarfBuzz pack it; the named-instance bits above are ignored. Every other source, every other
/// face, and a whole-table face whose shared read fails are returned unchanged, so they stream from
/// disk exactly as before and any error surfaces from that open.
pub(crate) fn pin_whole_table_face(
    source: &FontDataSource,
    face_index: u32,
) -> Cow<'_, FontDataSource> {
    let FontDataSource::OnDisk(path) = source else {
        // When: `source` is not `OnDisk`, its bytes are already in memory.
        return Cow::Borrowed(source);
    };
    if !file_face_lists_whole_kept_table(path, face_index & 0xFFFF) {
        // When: `file_face_lists_whole_kept_table` is false, keep streaming from disk.
        return Cow::Borrowed(source);
    }
    match shared_file_bytes(path, ANY_LIBRARY_MAX_LEN, "the font stack") {
        Ok(data) => {
            Cow::Owned(FontDataSource::Memory { name: path.to_string_lossy().into_owned(), data })
        }
        Err(err) => {
            // A failed shared read falls back to the stream, whose open reports its own error.
            log::debug!("not sharing font {}: {err:#}", path.display());
            Cow::Borrowed(source)
        }
    }
}

/// Test-only: the cache key `path` has now, to check later whether its slot was pruned.
#[cfg(test)]
fn test_key(path: &Path) -> FileKey {
    FileKey::new(path, &std::fs::metadata(path).expect("metadata"))
}

/// Test-only: whether the cache still has a slot for `key`.
#[cfg(test)]
fn test_has_slot(key: &FileKey) -> bool {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner).contains_key(key)
}

/// Test-only: whether a live buffer is cached for `key`, without reading the file.
// Lock order: `CACHE` map guard, then the per-file `slot` lock; no production path nests them.
#[cfg(test)]
fn test_is_live(key: &FileKey) -> bool {
    let map = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    map.get(key)
        .is_some_and(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).strong_count() > 0)
}

#[cfg(test)]
#[path = "font_bytes_tests.rs"]
mod font_bytes_tests;
