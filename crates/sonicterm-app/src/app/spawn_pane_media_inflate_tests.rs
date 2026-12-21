//! Direct zlib fixtures are fixed wire bytes, independent of the production inflater.

use super::super::spawn_pane_tests::pane_and_worker_handles;
use super::spawn_pane_media_tests::run;
use super::*;

/// One zlib stream containing a 2048 by 2 RGBA PNG, 108 bytes before compression.
const PNG_ZLIB: &str = "eJzrDPBz5+WS4mJgYOD19HAJYmDgADIZmDjYgOSZBpsYIGXs6eIYUjHn7bmFvAwGHAwGJlJ7/++XcVfg8HStVX5dywABD7bd4IMyGYp5J3/cKJfRlxkB4nm6+rmsc0poAgDj8xn2";

/// RGB and RGBA decompress to the same opaque pixel; decoding must hold neither pane lock.
#[test]
fn kitty_zlib_raw_decodes_outside_both_locks() {
    for (format, encoded) in [(24, "eJzjEpEDAABnAD0="), (32, "eJzjEpH7DwABowE8")] {
        let (pane, handles) = pane_and_worker_handles();
        let wire = format!("\x1b_Ga=t,i=9,o=z,s=1,v=1,f={format};{encoded}\x1b\\");
        let mut sent = Vec::new();
        let mut attempts = 0;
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
            |reply| sent.extend(reply),
        );
        assert_eq!(attempts, 1, "one worker decode for f={format}");
        assert_eq!(sent, b"\x1b_Gi=9;OK\x1b\\");
        assert_eq!(&*pane.inline_images.lock()[0].bgra, &[30, 20, 10, 255]);
    }
}

/// A continuation carries no format keys. Reassemble before inflating, read IHDR from the
/// inflated image, and size the placement from its source, not its retained bitmap.
#[test]
fn kitty_zlib_png_single_and_chunked_keep_source_dimensions() {
    for chunked in [false, true] {
        let (pane, handles) = pane_and_worker_handles();
        let header = "a=T,i=5,f=100,S=108,o=z";
        let wire = if chunked {
            let (first, last) = PNG_ZLIB.split_at(16);
            let start = format!("\x1b_G{header},m=1;{first}\x1b\\");
            assert!(run(&handles, start.as_bytes()).is_empty());
            assert!(pane.inline_images.lock().is_empty());
            format!("\x1b_Gm=0;{last}\x1b\\")
        } else {
            format!("\x1b_G{header};{PNG_ZLIB}\x1b\\")
        };
        assert_eq!(run(&handles, wire.as_bytes()), b"\x1b_Gi=5;OK\x1b\\");
        let images = pane.inline_images.lock();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].kitty.unwrap().source_px, (2048, 2));
        assert_eq!((images[0].width, images[0].height), (1024, 1));
        assert_eq!(&images[0].bgra[..4], &[30, 20, 10, 255]);
    }
}

/// Neither a bad checksum nor expansion beyond the declared cap may leave a partial image.
/// The RGB stream expands to 64 KiB for a three-byte budget; the PNG is valid but one byte over S.
#[test]
fn kitty_zlib_corruption_and_overflow_report_format_specific_errors() {
    let expansion = "eJztwQEBAAAAgJD+r+4ICgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGoADwAB";
    for (control, data, error) in [
        ("f=24,s=1,v=1", expansion, "EINVAL:"),
        ("f=24,s=1,v=1", "eJzjEpEDAABnACE=", "EINVAL:"),
        ("f=32,s=1,v=1", "eJzjEpEDAABnAD0=", "EINVAL:"),
        ("f=100,S=107", PNG_ZLIB, "EBADPNG:cannot decode"),
        ("f=100,S=16777217", PNG_ZLIB, "EBADPNG:cannot decode"),
        ("f=100,S=108", "AAAA", "EBADPNG:cannot decode"),
    ] {
        let (pane, handles) = pane_and_worker_handles();
        let wire = format!("\x1b_Ga=T,i=5,o=z,{control};{data}\x1b\\");
        let reply = run(&handles, wire.as_bytes());
        let text = std::str::from_utf8(&reply).unwrap();
        assert!(text.starts_with(&format!("\x1b_Gi=5;{error}")), "{control}: {text:?}");
        assert!(text.ends_with("\x1b\\"));
        assert!(pane.inline_images.lock().is_empty());
    }
}

/// A valid control proves the counter is connected. Both independent dimension limits must
/// stop the decode before even the first call to the inflater, regardless of compressed bytes.
#[test]
fn kitty_zlib_dimensions_are_checked_before_inflate() {
    for (dimensions, expected) in [("s=1,v=1", 1), ("s=8193,v=1", 0), ("s=2049,v=2048", 0)] {
        let (pane, handles) = pane_and_worker_handles();
        let wire = format!("\x1b_Ga=t,i=7,o=z,f=24,{dimensions};eJzjEpEDAABnAD0=\x1b\\");
        crate::app::media::INFLATE_CALLS.set(0);
        let reply = run(&handles, wire.as_bytes());
        let calls = crate::app::media::INFLATE_CALLS.get();
        assert_eq!(calls, expected, "{dimensions}");
        if expected == 0 {
            assert!(reply.starts_with(b"\x1b_Gi=7;EINVAL:"));
            assert!(pane.inline_images.lock().is_empty());
        } else {
            assert_eq!(reply, b"\x1b_Gi=7;OK\x1b\\");
        }
    }
}
