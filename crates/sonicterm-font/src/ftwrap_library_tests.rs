//! Regression contracts for the native operations owned by this sibling.

use super::*;

/// Faces retain their creating library until native face destruction completes.
#[test]
fn faces_retain_shared_library_ownership() {
    const SOURCE: &str = concat!(
        include_str!("ftwrap.rs"),
        "\n",
        include_str!("ftwrap_names.rs"),
        "\n",
        include_str!("ftwrap_metrics.rs"),
        "\n",
        include_str!("ftwrap_library.rs")
    );

    assert!(SOURCE.contains("struct LibraryInner"));
    assert!(SOURCE.contains("library: std::rc::Rc<LibraryInner>"));
    assert!(SOURCE.contains("library: std::rc::Rc::clone(&self.inner)"));
}

/// A native face remains usable after the caller releases its library wrapper.
#[test]
fn face_remains_valid_after_creating_library_drops() {
    let handle = FontDataHandle {
        source: FontDataSource::OnDisk(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("test-fonts/rec-mono/RecMonoSt.Helens-Regular.ttf"),
        ),
        index: 0,
        variation: 0,
        origin: crate::locator::FontOrigin::FontDirs,
        coverage: None,
    };
    let face = {
        let library = Library::new().unwrap();
        library.face_from_locator(&handle).unwrap()
    };

    assert!(!face.family_name().is_empty());
    drop(face);
}

/// Disk fonts keep callback streams rather than mappings of mutable files.
#[test]
fn disk_streams_use_callback_io_and_size_proofs_name_the_real_initializer() {
    const SOURCE: &str = concat!(
        include_str!("ftwrap.rs"),
        "\n",
        include_str!("ftwrap_names.rs"),
        "\n",
        include_str!("ftwrap_metrics.rs"),
        "\n",
        include_str!("ftwrap_library.rs")
    );
    const RASTERIZER: &str = include_str!("rasterizer/freetype.rs");

    assert!(!SOURCE.contains("MmapOptions"));
    assert!(!SOURCE.contains("StreamBacking::Map"));
    assert!(!RASTERIZER.contains("face_from_locator set a character size"));
}

/// A static face needs one count query and one face open. Its metadata must match
/// a direct open, including the locator used later by shaping and rasterization.
#[test]
fn startup_disk_static_face_opens_once_after_the_count_query() {
    let source = FontDataSource::OnDisk(fixture_path());
    let origin = crate::locator::FontOrigin::FontDirs;
    let expected = ParsedFont::from_locator(&FontDataHandle {
        source: source.clone(),
        index: 0,
        variation: 0,
        origin: origin.clone(),
        coverage: None,
    })
    .unwrap();
    let mut faces = Vec::new();
    FACE_OPENS.with(|opens| opens.set(0));
    crate::parser::parse_and_collect_font_info(&source, &mut faces, origin).unwrap();
    let opened = FACE_OPENS.with(std::cell::Cell::get);
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].handle, expected.handle);
    assert_eq!(faces[0].names().full_name, expected.names().full_name);
    assert_eq!(opened, 2, "one count query and one static face");
}

fn fixture_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("test-fonts/rec-mono/RecMonoSt.Helens-Regular.ttf")
}

/// The OS file cursor reveals a discarded read-ahead buffer without timing the callback.
/// A later read crossing its end must still return the full requested range, even backwards.
#[test]
fn startup_disk_nearby_ranges_reuse_read_ahead_without_short_reads() {
    let path = fixture_path();
    let bytes = std::fs::read(&path).unwrap();
    let stream = FreeTypeStream::open_path(&path).unwrap();
    let read = |offset: usize, count: usize| {
        let mut output = vec![0; count];
        let copied =
            // SAFETY: stream stays live until close, and output owns count writable bytes.
            unsafe { FreeTypeStream::read(stream, offset as _, output.as_mut_ptr(), count as _) };
        output.truncate(copied as usize);
        assert_eq!(output, bytes[offset..(offset + count).min(bytes.len())]);
    };
    let cursor = || {
        let owner =
            // SAFETY: stream owns this descriptor, borrowed only between callback invocations.
            unsafe { &*((*stream).descriptor.pointer as *const FreeTypeStream) };
        let StreamBacking::File(file, ..) = &owner.backing else { panic!("ordinary disk font") };
        file.get_ref().stream_position().unwrap() as usize
    };
    read(0, 4);
    let buffered_end = cursor();
    assert!(buffered_end > 32 && buffered_end + 32 < bytes.len());
    read(16, 8);
    let nearby_end = cursor();
    read(buffered_end - 4, 16);
    read(3, 12);
    read(1, buffered_end + 32);
    read(bytes.len() - 3, 8);
    read(bytes.len(), 8);
    read(0, 0);
    // SAFETY: no callback is active and this is the stream's only close.
    unsafe { FreeTypeStream::close(stream) };
    assert_eq!(nearby_end, buffered_end, "a buffered range must not refill from disk");
}
