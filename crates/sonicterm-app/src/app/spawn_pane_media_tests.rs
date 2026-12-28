//! Pins the VT worker's kitty path end to end: Claude Code's chunked virtual PNG is stored for
//! placeholders, its delete removes it, a failed decode is reported, and a query's reply precedes
//! the replies of sequences after it.

use std::sync::Arc;

use base64::Engine;
use sonicterm_render_model::KittyShow;

use super::super::spawn_pane_tests::pane_and_worker_handles;
use super::*;

/// A small real PNG.
pub(super) fn png() -> Vec<u8> {
    let mut encoded = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        4,
        2,
        image::Rgba([9, 8, 7, 255]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut encoded), image::ImageFormat::Png)
    .expect("encoding a PNG in memory cannot fail");
    encoded
}

/// Run `bytes` through the production worker path, returning every reply it sent, in order.
pub(super) fn run(handles: &PaneVtHandles, bytes: &[u8]) -> Vec<u8> {
    let mut sent = Vec::new();
    process_pane_vt_batch_with(
        handles,
        bytes,
        None,
        &mut None,
        &mut SyncLatch::default(),
        super::super::super::media::decode_inline_image,
        |_| {},
        Instant::now,
        |reply| sent.extend(reply),
    );
    sent
}

/// Claude Code's transmit: the PNG chunked at `chunk` base64 characters, quiet, virtual.
fn claude_code_transmit(image_id: u32, chunk: usize) -> Vec<u8> {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let pieces: Vec<&str> =
        payload.as_bytes().chunks(chunk).map(|piece| std::str::from_utf8(piece).unwrap()).collect();
    let mut stream = String::new();
    for (index, piece) in pieces.iter().enumerate() {
        let more = u8::from(index + 1 < pieces.len());
        if index == 0 {
            // When: index is 0, the first chunk carries the whole control section.
            stream.push_str(&format!(
                "\x1b_Ga=T,t=d,f=100,q=2,U=1,i={image_id},c=4,r=2,m={more};{piece}\x1b\\"
            ));
        } else {
            stream.push_str(&format!("\x1b_Gm={more};{piece}\x1b\\"));
        }
    }
    stream.into_bytes()
}

#[test]
fn a_chunked_virtual_png_is_stored_for_placeholders_and_deleted() {
    // The image is kept, tagged virtual with its box, not drawn at the cursor, and a=d,d=I frees it.
    let (pane, handles) = pane_and_worker_handles();
    let replies = run(&handles, &claude_code_transmit(77, 16));
    assert!(replies.is_empty(), "q=2 sends nothing");
    {
        let images = pane.inline_images.lock();
        assert_eq!(images.len(), 1);
        let tag = images[0].kitty.expect("tagged");
        assert_eq!((tag.image_id, tag.show), (77, KittyShow::Virtual { cols: 4, rows: 2 }));
        assert!(!images[0].draws_at_anchor());
        assert_eq!((images[0].width, images[0].height), (4, 2));
    }
    run(&handles, b"\x1b_Ga=d,d=I,i=77,q=2\x1b\\");
    assert!(pane.inline_images.lock().is_empty());
}

#[test]
fn a_query_is_answered_before_a_later_device_attributes_reply() {
    // Claude Code's probe followed by DA: the kitty OK must arrive first.
    let (_pane, handles) = pane_and_worker_handles();
    let replies = run(&handles, b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c");
    let text = String::from_utf8_lossy(&replies);
    let ok = text.find("\x1b_Gi=31;OK\x1b\\").expect("the probe is answered OK");
    let device_attributes = text.find("\x1b[?").expect("DA is answered");
    assert!(ok < device_attributes, "replies out of order: {text:?}");
}

#[test]
fn a_transmit_that_does_not_decode_is_reported() {
    // A loud transmit of bytes that are not PNG stores nothing and replies with an error.
    let (pane, handles) = pane_and_worker_handles();
    let replies = run(&handles, b"\x1b_Ga=T,f=100,i=5;AAAA\x1b\\");
    assert!(String::from_utf8_lossy(&replies).contains("i=5;EBADPNG"));
    assert!(pane.inline_images.lock().is_empty());
}

#[test]
fn a_loud_transmit_is_acknowledged_after_storing() {
    // Without q, a successful transmit replies OK once the image is stored.
    let (pane, handles) = pane_and_worker_handles();
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let replies = run(&handles, format!("\x1b_Ga=t,f=100,i=6;{payload}\x1b\\").as_bytes());
    assert_eq!(replies, b"\x1b_Gi=6;OK\x1b\\".to_vec());
    assert_eq!(pane.inline_images.lock().len(), 1);
}

#[test]
fn the_pane_charge_counts_kitty_pixels_once() {
    // Two placements of one image charge the pane for one pixel buffer.
    let (pane, handles) = pane_and_worker_handles();
    run(&handles, &claude_code_transmit(8, 4096));
    run(&handles, b"\x1b_Ga=p,U=1,i=8,p=2,q=2\x1b\\");
    let images = pane.inline_images.lock();
    assert_eq!(images.len(), 2);
    assert!(Arc::ptr_eq(&images[0].bgra, &images[1].bgra), "placements share the buffer");
    let retained = super::super::super::media::retained_inline_media(&images);
    assert_eq!(retained.bytes, 4 * 2 * 4);
}

/// A kitty transmit with a second placement, then an anchored image, on one pane: the pool charge
/// and `measure_pane` both report the pane's two pixel buffers once each, never the shared kitty
/// buffer twice. The idle-pane pass trims the same store and leaves the charge equal to what
/// remains.
#[test]
fn kitty_and_anchored_images_share_one_charge_measure_and_trim() {
    let (pane, handles) = pane_and_worker_handles();
    run(&handles, &claude_code_transmit(8, 4096));
    run(&handles, b"\x1b_Ga=p,U=1,i=8,p=2,q=2\x1b\\");
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    run(&handles, format!("\x1b_Ga=T,f=100,i=9,q=2;{payload}\x1b\\").as_bytes());
    let pool = Arc::clone(handles.inline_media_charge.lock().pool());
    let expected = 2 * (4 * 2 * 4);
    assert_eq!(pane.inline_images.lock().len(), 3, "two kitty placements and one anchored image");
    assert_eq!(pool.bytes(), expected, "the charge counts each pixel buffer once");
    let measured = super::super::super::retention::measure_pane(&pane).expect("uncontended");
    assert_eq!(measured.inline_media.bytes, expected);
    assert_eq!(measured.inline_media.items, 2);
    let reclaimed = super::super::super::retention::trim_panes_over_pool_ceiling(&pool, [&pane]);
    assert_eq!(reclaimed, 0, "under the ceiling, the idle pass leaves both buffers");
    assert_eq!(
        pool.bytes(),
        super::super::super::media::retained_inline_media(&pane.inline_images.lock()).bytes
    );
}

/// Over the process ceiling, the idle-pane pass trims a pane holding kitty placements and an
/// anchored image as one store: whole pixel buffers go, oldest first, every placement of an evicted
/// kitty image with it, the newest buffer stays, and the pane's charge falls by exactly what went.
#[test]
fn the_idle_pass_trims_mixed_kitty_and_anchored_media_over_the_ceiling() {
    use super::super::super::media::{apply_kitty, KittyOp, MAX_SINGLE_INLINE_IMAGE_BYTES};
    use sonicterm_vt::vt::KittyCommand;

    let pool = crate::app::media::InlineMediaPool::new();
    let pane_on = |pool: &Arc<crate::app::media::InlineMediaPool>| {
        let parser = sonicterm_vt::vt::Parser::new_with_staging_pool(
            sonicterm_grid::grid::Grid::new(80, 24),
            None,
            sonicterm_vt::vt::CaptureStagingPool::new(),
        );
        PaneState::new_with_media_pool(Arc::new(Mutex::new(parser)), None, pool)
    };
    // One full-size pixel buffer with a fresh id, as a decode produces.
    let buffer = |id: u64| InlineImage {
        scroll_mark: 0,
        id,
        row: 0,
        col: 0,
        width: 1024,
        height: 1024,
        bgra: Arc::from(vec![0u8; MAX_SINGLE_INLINE_IMAGE_BYTES]),
        kitty: None,
    };
    // Merge one operation's result under the pane's charge, as the VT worker does.
    let merge = |pane: &PaneState, operation: KittyOp| {
        let evicted = {
            let mut images = pane.inline_images.lock();
            let (_, mut removed) = apply_kitty(&mut images, operation);
            removed.extend(super::super::super::media::trim_inline_images_charged(
                &mut images,
                &pane.inline_media_charge,
            ));
            removed
        };
        drop(evicted);
    };
    let command = |control: &str| KittyCommand::parse(control.as_bytes()).expect("valid");

    // The target pane: kitty image 8 with two placements, an anchored image, then kitty image 9.
    let pane = pane_on(&pool);
    let early: Vec<PaneState> = (0..3).map(|_| pane_on(&pool)).collect();
    merge(&pane, KittyOp::Transmit(command("a=T,U=1,i=8,p=1"), buffer(1), None));
    merge(&pane, KittyOp::Place(command("a=p,U=1,i=8,p=2"), 0, 0, 0));
    {
        let evicted = {
            let mut images = pane.inline_images.lock();
            images.push(buffer(2));
            super::super::super::media::trim_inline_images_charged(
                &mut images,
                &pane.inline_media_charge,
            )
        };
        drop(evicted);
    }
    merge(&pane, KittyOp::Transmit(command("a=T,U=1,i=9"), buffer(3), None));
    assert_eq!(
        pane.inline_images.lock().len(),
        4,
        "two placements of 8, the anchored image, and 9"
    );

    // Siblings push the pool past its ceiling, as the retention tests do.
    let fill = |sibling: &PaneState, first_id: u64, count: u64| {
        for id in first_id..first_id + count {
            let evicted = {
                let mut images = sibling.inline_images.lock();
                images.push(buffer(id));
                super::super::super::media::trim_inline_images_charged(
                    &mut images,
                    &sibling.inline_media_charge,
                )
            };
            drop(evicted);
        }
    };
    for (index, sibling) in early.iter().enumerate() {
        fill(sibling, 1_000_000 + 1_000 * index as u64, 16);
    }
    let mut crowd = Vec::new();
    while pool.bytes() <= super::super::super::media::MAX_PROCESS_INLINE_MEDIA_BYTES
        && crowd.len() < 64
    {
        let late = pane_on(&pool);
        fill(&late, 2_000_000 + 1_000 * crowd.len() as u64, 4);
        crowd.push(late);
    }
    assert!(pool.bytes() > super::super::super::media::MAX_PROCESS_INLINE_MEDIA_BYTES);

    let pool_before = pool.bytes();
    let reclaimed = super::super::super::retention::trim_panes_over_pool_ceiling(&pool, [&pane]);
    assert_eq!(reclaimed, 2 * MAX_SINGLE_INLINE_IMAGE_BYTES, "image 8 and the anchored image go");
    assert_eq!(pool_before - pool.bytes(), reclaimed, "the charge falls by exactly what went");
    let images = pane.inline_images.lock();
    let survivors: Vec<_> =
        images.iter().map(|image| (image.id, image.kitty.map(|tag| tag.image_id))).collect();
    assert_eq!(survivors, vec![(3, Some(9))], "only the newest buffer, image 9, survives");
}

/// The text of `pane`'s visible row `row`, trailing blanks trimmed.
fn row_text(pane: &PaneState, row: u16) -> String {
    let parser = pane.parser.lock();
    parser.grid().row(row).iter().map(|cell| cell.ch).collect::<String>().trim_end().to_owned()
}

/// Through the worker, a direct kitty PNG is anchored at the cursor cell in its `c` x `r` box, and
/// the text written after it lands on the row below the image instead of on it.
#[test]
fn a_direct_png_is_anchored_at_the_cursor_and_text_follows_below_it() {
    let (pane, handles) = pane_and_worker_handles();
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    run(&handles, format!("ab\x1b_Ga=T,f=100,q=2,c=8,r=3;{payload}\x1b\\\r\nX").as_bytes());
    let images = pane.inline_images.lock();
    assert_eq!(images.len(), 1);
    let tag = images[0].kitty.expect("tagged");
    assert_eq!((images[0].row, images[0].col), (0, 2), "anchored where the APC ended");
    assert_eq!(tag.show, KittyShow::Anchored { cols: 8, rows: 3 });
    drop(images);
    assert_eq!(row_text(&pane, 0), "ab");
    assert_eq!(row_text(&pane, 3), "X", "rows 0..=2 belong to the image; text starts on row 3");
}

/// An image placed near the bottom scrolls the screen; with its scroll mark it is drawn on the rows
/// it occupies after the scroll, and the following text lands on the row after its last row.
#[test]
fn an_image_at_the_bottom_scrolls_with_its_text() {
    let (pane, handles) = pane_and_worker_handles();
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    run(
        &handles,
        format!("\x1b[23;1H\x1b_Ga=T,f=100,q=2,c=8,r=3;{payload}\x1b\\\r\nend").as_bytes(),
    );
    let lines_scrolled = pane.parser.lock().grid().lines_scrolled();
    let images = pane.inline_images.lock();
    let image = &images[0];
    assert_eq!((image.row, image.scroll_mark), (22, 0), "anchored on row 22 before any scroll");
    assert_eq!(lines_scrolled, 2, "one scroll for the image's third row, one for the newline");
    let drawn_top = u64::from(image.row) - (lines_scrolled - image.scroll_mark);
    drop(images);
    assert_eq!(drawn_top, 20, "the image now covers rows 20..=22");
    assert_eq!(row_text(&pane, 23), "end", "the text follows the image's last row");
}

/// Only an image the pane actually holds moves the cursor: a transmit that does not decode, and a
/// placement of an image that is not stored, are refused and leave the text where it was written.
#[test]
fn a_refused_image_leaves_the_cursor_still() {
    for stream in
        ["ab\x1b_Ga=T,f=100,q=2,i=5,c=8,r=3;AAAA\x1b\\X", "ab\x1b_Ga=p,q=2,i=9,c=8,r=3\x1b\\X"]
    {
        let (pane, handles) = pane_and_worker_handles();
        run(&handles, stream.as_bytes());
        assert!(pane.inline_images.lock().is_empty(), "nothing is held for {stream:?}");
        assert_eq!(row_text(&pane, 0), "abX", "the cursor stayed for {stream:?}");
    }
}

/// A placement of a stored image moves the cursor by its box once it is placed.
#[test]
fn a_placement_of_a_stored_image_moves_the_cursor() {
    let (pane, handles) = pane_and_worker_handles();
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    run(&handles, format!("\x1b_Ga=t,f=100,q=2,i=5;{payload}\x1b\\").as_bytes());
    run(&handles, b"ab\x1b_Ga=p,q=2,i=5,c=4,r=2\x1b\\\r\nX");
    assert_eq!(row_text(&pane, 2), "X", "rows 0..=1 belong to the placement");
}

/// A 2 x 12 px Sixel: two columns of two six-pixel bands.
const SIXEL_TWO_BANDS: &str = "\x1bPq#1~~-~~\x1b\\";

/// Through the worker, text after a Sixel image starts on the row below it: on 10 x 5 px cells a
/// 12 px tall image covers rows 0..=2, so the cursor ends on row 2 in the image's column and the
/// line feed after the image puts the text on row 3.
#[test]
fn text_after_a_sixel_image_starts_below_it() {
    let (pane, handles) = pane_and_worker_handles();
    pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
    run(&handles, format!("ab{SIXEL_TWO_BANDS}\r\nX").as_bytes());
    assert_eq!(pane.inline_images.lock().len(), 1, "the image is held");
    assert_eq!(row_text(&pane, 0), "ab");
    assert_eq!(row_text(&pane, 3), "X", "rows 0..=2 belong to the image; text starts on row 3");
}

/// Through the worker, an iTerm2 image moves the cursor just right of its bottom-right cell, so
/// the line feed after it starts the text below the image; `doNotMoveCursor=1` keeps the cursor
/// where the image started.
#[test]
fn text_after_an_iterm2_image_starts_below_it_unless_told_not_to_move() {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    for (attributes, text_row) in [("inline=1", 2), ("inline=1;doNotMoveCursor=1", 1)] {
        let (pane, handles) = pane_and_worker_handles();
        // The 4 x 2 px PNG covers 2 x 2 cells of 2 x 1 px.
        pane.parser.lock().set_cell_pixel_size(2.0, 1.0);
        run(&handles, format!("ab\x1b]1337;File={attributes}:{payload}\x07\r\nX").as_bytes());
        assert_eq!(pane.inline_images.lock().len(), 1, "the image is held for {attributes}");
        assert_eq!(row_text(&pane, text_row), "X", "text row for {attributes}");
    }
}

/// A Sixel or iTerm2 image that does not decode is not held, so the cursor stays where the text
/// left it.
#[test]
fn an_undecodable_sixel_or_iterm2_image_leaves_the_cursor_still() {
    for stream in ["ab\x1bPq\x1b\\X", "ab\x1b]1337;File=inline=1:AAAA\x07X"] {
        let (pane, handles) = pane_and_worker_handles();
        pane.parser.lock().set_cell_pixel_size(2.0, 1.0);
        run(&handles, stream.as_bytes());
        assert!(pane.inline_images.lock().is_empty(), "nothing is held for {stream:?}");
        assert_eq!(row_text(&pane, 0), "abX", "the cursor stayed for {stream:?}");
    }
}

/// Only an exact `doNotMoveCursor=1` attribute keeps the cursor; other values and names move it.
#[test]
fn only_do_not_move_cursor_1_keeps_the_cursor() {
    assert!(iterm2_keeps_cursor("File=inline=1;doNotMoveCursor=1"));
    assert!(iterm2_keeps_cursor("File=doNotMoveCursor=1;inline=1"));
    for metadata in
        ["File=inline=1", "File=inline=1;doNotMoveCursor=0", "File=name=doNotMoveCursor=1"]
    {
        assert!(!iterm2_keeps_cursor(metadata), "{metadata:?} moves the cursor");
    }
}

/// An untyped kitty payload, one whose control section does not parse, is drawn at its cursor
/// like an ordinary image but owes no cursor move; Sixel and iTerm2 images do.
#[test]
fn an_untyped_kitty_payload_owes_no_cursor_move() {
    let image = |protocol, metadata: &str| {
        let media = MediaEvent {
            protocol,
            row: 0,
            col: 0,
            metadata: metadata.to_owned(),
            data: Vec::new(),
            scroll_mark: 0,
        };
        let decoded = InlineImage {
            id: 1,
            row: 0,
            col: 0,
            scroll_mark: 0,
            width: 4,
            height: 2,
            bgra: Arc::from(vec![0u8; 32]),
            kitty: None,
        };
        ordinary_image_move(&media, &decoded)
    };
    assert_eq!(image(MediaProtocol::Kitty, "not a control section"), None);
    assert_eq!(image(MediaProtocol::Sixel, ""), Some(ImageCursorMove::Sixel { image_px: (4, 2) }));
    assert_eq!(
        image(MediaProtocol::Iterm2File, "File=inline=1"),
        Some(ImageCursorMove::Iterm2 { image_px: (4, 2) })
    );
}

// Track the exact FIFO by the decoder's physical ids, not global id arithmetic. Home the
// cursor before every command so a refused replacement cannot hide behind margin scrolling.
#[test]
fn draw_media_held_text_preserves_sixel_and_quiet_kitty_fifo() {
    use crate::app::media::{MAX_PROCESS_INLINE_MEDIA_BYTES, MIN_PANE_INLINE_MEDIA_BYTES};
    for floor in [false, true] {
        let sixel = if floor {
            format!("\x1bPq#1{}!1024~\x1b\\", "-".repeat(170))
        } else {
            SIXEL_TWO_BANDS.to_owned()
        };
        let side = if floor { 1024 } else { 2 };
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            side,
            side,
            image::Rgba([9, 8, 7, 255]),
        ))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
        let payload = base64::engine::general_purpose::STANDARD.encode(encoded.into_inner());
        let kitty = format!("\x1b_Ga=T,f=100,q=2,c=2,r=3;{payload}\x1b\\");
        for (command, text_row) in [(&sixel, if floor { 2 } else { 3 }), (&kitty, 3)] {
            let stream = format!("\x1b[H{command}\r\nX\x1b[6n");
            let mut results = Vec::new();
            for committed in [false, true] {
                let (mut pane, handles) = pane_and_worker_handles();
                let pool = Arc::clone(handles.inline_media_charge.lock().pool());
                let peers: Vec<_> = if floor {
                    (1..MAX_PROCESS_INLINE_MEDIA_BYTES / MIN_PANE_INLINE_MEDIA_BYTES)
                        .map(|_| pool.new_charge())
                        .collect()
                } else {
                    Vec::new()
                };
                if floor {
                    assert_eq!(pool.pane_budget(), MIN_PANE_INLINE_MEDIA_BYTES);
                }
                pane.parser.lock().set_cell_pixel_size(10.0, if floor { 512.0 } else { 5.0 });
                let limit = if floor { 1 } else { 128 };
                let mut fifo = std::collections::VecDeque::new();
                let mut observations = Vec::new();
                let mut reader = None;
                for turn in 1..=limit + limit.max(2) {
                    let replies = run(&handles, stream.as_bytes());
                    let cursor = pane.parser.lock().grid().cursor;
                    assert_eq!((cursor.row, cursor.col), (text_row, 1));
                    assert_eq!(row_text(&pane, text_row), "X");
                    assert_eq!(replies, format!("\x1b[{};2R", text_row + 1).as_bytes());
                    let images = pane.inline_images.lock();
                    let newest = images.last().unwrap();
                    assert!(fifo.back().is_none_or(|prior| *prior < newest.id));
                    fifo.push_back(newest.id);
                    if fifo.len() > limit {
                        fifo.pop_front();
                    }
                    assert!(images.iter().map(|image| image.id).eq(fifo.iter().copied()));
                    if floor {
                        assert_eq!(newest.bgra.len(), MIN_PANE_INLINE_MEDIA_BYTES);
                    }
                    assert_eq!(pool.bytes(), images.len() * newest.bgra.len());
                    observations.push((
                        cursor.row,
                        cursor.col,
                        replies,
                        images.len(),
                        pool.bytes(),
                    ));
                    drop(images);
                    if turn == limit && committed {
                        pane.activate_display();
                        reader = Some(Arc::clone(pane.display_view().unwrap()));
                    }
                }
                results.push(observations);
                drop((reader, pane, handles, peers));
                assert_eq!((pool.bytes(), pool.live_charges()), (0, 0));
            }
            assert_eq!(results[0], results[1]);
        }
    }
}

/// The wire reply and stored tag must agree on the fresh id; never assume a particular allocator seed.
fn numbered_upload(pane: &PaneState, handles: &PaneVtHandles, data: &str) -> u32 {
    let wire = format!("\x1b_Ga=t,I=13,s=1,v=1,f=24;{data}\x1b\\");
    let reply = run(handles, wire.as_bytes());
    let text = std::str::from_utf8(&reply).unwrap();
    let id: u32 = text
        .strip_prefix("\x1b_Gi=")
        .and_then(|tail| tail.strip_suffix(",I=13;OK\x1b\\"))
        .unwrap_or_else(|| panic!("expected allocated id and number, got {text:?}"))
        .parse()
        .unwrap();
    assert_ne!(id, 0);
    let images = pane.inline_images.lock();
    let tag = images.last().expect("numbered upload retained").kitty.unwrap();
    assert_eq!((tag.image_id, tag.show), (id, KittyShow::Upload));
    id
}

/// A repeated number allocates distinct ids without replacing an explicit id in the same pane.
#[test]
fn kitty_number_assigns_fresh_ids_and_preserves_prior_pixels() {
    let (pane, handles) = pane_and_worker_handles();
    run(&handles, b"\x1b_Ga=t,i=1,s=1,v=1,f=24;AAAA\x1b\\");
    let first = numbered_upload(&pane, &handles, "/wAA");
    let second = numbered_upload(&pane, &handles, "AAD/");
    assert_ne!(first, second);
    assert!(![first, second].contains(&1));
    let images = pane.inline_images.lock();
    assert_eq!(images.len(), 3);
    assert_eq!(&*images[0].bgra, &[0, 0, 0, 255]);
    assert_eq!(&*images[1].bgra, &[0, 0, 255, 255]);
    assert_eq!(&*images[2].bgra, &[255, 0, 0, 255]);
}

/// Placing an older id last must not make its pixels the newest transmission for the number.
#[test]
fn kitty_number_places_newest_transmission_not_last_placement() {
    let (pane, handles) = pane_and_worker_handles();
    let first = numbered_upload(&pane, &handles, "/wAA");
    let latest = numbered_upload(&pane, &handles, "AAD/");
    run(&handles, format!("\x1b_Ga=p,i={first},p=8\x1b\\").as_bytes());
    let reply = run(&handles, b"\x1b_Ga=p,I=13,p=7\x1b\\");
    assert_eq!(reply, format!("\x1b_Gi={latest},I=13,p=7;OK\x1b\\").as_bytes());
    let images = pane.inline_images.lock();
    let placed = images.last().unwrap();
    assert_eq!(&*placed.bgra, &[255, 0, 0, 255]);
    let tag = placed.kitty.unwrap();
    assert_eq!((tag.image_id, tag.placement_id), (latest, 7));
    assert!(placed.draws_at_anchor());
}

/// Lowercase keeps data, uppercase frees only the latest image, and p limits both to one placement.
#[test]
fn kitty_number_deletes_select_one_image_and_never_reply() {
    for selector in ["n", "N"] {
        let (pane, handles) = pane_and_worker_handles();
        let first = numbered_upload(&pane, &handles, "/wAA");
        let latest = numbered_upload(&pane, &handles, "AAD/");
        for placement in [4, 5] {
            let wire = format!("\x1b_Ga=p,I=13,p={placement},q=2\x1b\\");
            assert!(run(&handles, wire.as_bytes()).is_empty());
        }
        let wire = format!("\x1b_Ga=d,d={selector},I=13,p=4\x1b\\");
        assert!(run(&handles, wire.as_bytes()).is_empty());
        {
            let images = pane.inline_images.lock();
            assert_eq!(images.len(), 2);
            assert!(images.iter().any(|image| image.kitty.unwrap().image_id == first));
            let remaining =
                images.iter().find(|image| image.kitty.unwrap().image_id == latest).unwrap();
            assert_eq!(remaining.kitty.unwrap().placement_id, 5);
        }
        let wire = format!("\x1b_Ga=d,d={selector},I=13\x1b\\");
        assert!(run(&handles, wire.as_bytes()).is_empty());
        let expected = if selector == "n" { latest } else { first };
        let reply = run(&handles, b"\x1b_Ga=p,I=13\x1b\\");
        assert_eq!(reply, format!("\x1b_Gi={expected},I=13;OK\x1b\\").as_bytes());
        assert_eq!(pane.inline_images.lock().len(), if selector == "n" { 2 } else { 1 });
    }
}

/// A missing number is echoed even without an id. Quiet suppresses replies, not the store operation.
#[test]
fn kitty_number_quiet_modes_and_missing_placement() {
    let (pane, handles) = pane_and_worker_handles();
    for quiet in [0, 1, 2] {
        let wire = format!("\x1b_Ga=p,I=13,q={quiet}\x1b\\");
        let reply = run(&handles, wire.as_bytes());
        let missing = b"\x1b_GI=13;ENOENT:no such image\x1b\\";
        assert_eq!(reply, if quiet == 2 { &[][..] } else { missing.as_slice() });
    }
    assert!(pane.inline_images.lock().is_empty());
    for quiet in [1, 2] {
        let wire = format!("\x1b_Ga=T,I=13,q={quiet},s=1,v=1,f=24;AAAA\x1b\\");
        assert!(run(&handles, wire.as_bytes()).is_empty());
        assert_eq!(pane.inline_images.lock().len(), quiet);
    }
}

/// The host resolves the id before the parser answers the DA1 in the same PTY read.
#[test]
fn kitty_number_reply_precedes_da1() {
    let (pane, handles) = pane_and_worker_handles();
    let reply = run(&handles, b"\x1b_Ga=t,I=13,s=1,v=1,f=24;AAAA\x1b\\\x1b[c");
    assert!(reply.starts_with(b"\x1b_Gi="), "{:?}", String::from_utf8_lossy(&reply));
    let id = pane.inline_images.lock()[0].kitty.unwrap().image_id;
    assert_ne!(id, 0);
    assert_eq!(reply, format!("\x1b_Gi={id},I=13;OK\x1b\\\x1b[?62;4c").as_bytes());
}

/// A cropped placement moves by its natural pixel box, or its explicit cell box, before following text.
#[test]
fn kitty_crop_moves_by_the_visible_source_box() {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    for (keys, expected) in [
        ("x=1,y=1,w=2,h=1", (0, 2)),
        ("x=3,y=1,w=0,h=0", (0, 1)),
        ("x=2,y=1,w=4294967295,h=9", (0, 2)),
        ("x=2,y=1,c=6,r=3", (2, 6)),
        ("x=4,w=1", (0, 0)),
        ("x=1,y=1,U=1", (0, 0)),
        ("x=1,y=1,C=1", (0, 0)),
    ] {
        for place in [false, true] {
            let (pane, handles) = pane_and_worker_handles();
            pane.parser.lock().set_cell_pixel_size(1.0, 1.0);
            let wire = if place {
                format!("\x1b_Ga=t,i=8,f=100,q=2;{payload}\x1b\\\x1b_Ga=p,i=8,{keys}\x1b\\X")
            } else {
                format!("\x1b_Ga=T,i=8,f=100,{keys};{payload}\x1b\\X")
            };
            run(&handles, wire.as_bytes());
            let parser = pane.parser.lock();
            let cursor = parser.grid().cursor;
            assert_eq!(
                (cursor.row, cursor.col),
                (expected.0, expected.1 + 1),
                "{keys}, place={place}"
            );
            assert_eq!(parser.grid().row(expected.0)[usize::from(expected.1)].ch, 'X');
        }
    }
}

/// Only a source rectangle differs: identical placements compare equal, distinct crops do not,
/// and oversized or zero extents canonicalize to the same remaining source pixels.
#[test]
fn kitty_crop_is_stored_clamped_and_replaced_per_placement() {
    let (pane, handles) = pane_and_worker_handles();
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    run(&handles, format!("\x1b_Ga=t,i=8,f=100;{payload}\x1b\\").as_bytes());
    let place = |keys: &str| {
        let wire = format!("\x1b_Ga=p,i=8,p=3,C=1,{keys}\x1b\\");
        assert_eq!(run(&handles, wire.as_bytes()), b"\x1b_Gi=8,p=3;OK\x1b\\");
        let images = pane.inline_images.lock();
        assert_eq!(images.len(), 1);
        let tag = images[0].kitty.unwrap();
        assert_eq!(tag.source_px, (4, 2));
        tag
    };
    let clipped = place("x=1,y=1,w=3,h=1");
    assert_ne!(clipped, place("x=0,y=0,w=3,h=1"));
    assert_eq!(clipped, place("x=1,y=1,w=0,h=0"));
    assert_eq!(clipped, place("x=1,y=1,w=4294967295,h=4294967295"));
}

/// Replacing a numbered upload by its id with identical pixels drops the number from the tag.
/// Nothing else about its client identity changes, and the number must no longer place it.
#[test]
fn kitty_number_is_part_of_the_stored_tag() {
    let (pane, handles) = pane_and_worker_handles();
    let id = numbered_upload(&pane, &handles, "AAAA");
    let numbered = pane.inline_images.lock()[0].kitty.unwrap();
    let wire = format!("\x1b_Ga=t,i={id},s=1,v=1,f=24;AAAA\x1b\\");
    assert_eq!(run(&handles, wire.as_bytes()), format!("\x1b_Gi={id};OK\x1b\\").as_bytes());
    let ordinary = pane.inline_images.lock()[0].kitty.unwrap();
    assert_eq!(ordinary.image_id, numbered.image_id);
    assert_eq!(ordinary.source_px, numbered.source_px);
    assert_eq!(ordinary.show, numbered.show);
    assert_ne!(ordinary, numbered);
    assert_eq!(run(&handles, b"\x1b_Ga=p,I=13\x1b\\"), b"\x1b_GI=13;ENOENT:no such image\x1b\\");
}

/// A 64x64 RGBA thumbnail is uploaded once, then placed as independent, quiet 8x1 cell rows.
/// Replaying the same placement ids must move the anchors without growing the shared store.
#[test]
fn kitty_thumbnail_rows_coexist_replay_and_delete() {
    check_thumbnail_rows(0);
}

/// A partly scrolled upload places just the last two bands at the first visible rows.
#[test]
fn kitty_thumbnail_scrolled_rows_do_not_restore_hidden_bands() {
    check_thumbnail_rows(2);
}

/// Each band is a different color. All placements share the upload, even after replay.
fn check_thumbnail_rows(first_band: u16) {
    let (pane, handles) = pane_and_worker_handles();
    let pixels: Vec<u8> = (0..64u8).flat_map(|row| [row, 20, 30, 255].repeat(64)).collect();
    let payload = base64::engine::general_purpose::STANDARD.encode(pixels);
    let mut chunks = payload.as_bytes().chunks(4096).peekable();
    let mut header = "a=t,t=d,f=32,s=64,v=64,i=71,q=2,";
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        let body = std::str::from_utf8(chunk).unwrap();
        let wire = format!("\x1b_G{header}m={more};{body}\x1b\\");
        assert!(run(&handles, wire.as_bytes()).is_empty());
        assert_eq!(pane.inline_images.lock().len(), usize::from(more == 0));
        header = "";
    }
    let upload = pane.inline_images.lock()[0].clone();
    assert_eq!(upload.kitty.unwrap().show, KittyShow::Upload);
    assert_eq!((upload.width, upload.height), (64, 64));
    let mut first_frame = Vec::new();
    for frame in 0..3 {
        for band in first_band..4 {
            let placement = band + 1;
            let top = band * 16;
            let row = frame + band - first_band + 1;
            let wire = format!("\x1b[{row};3H\x1b_Ga=p,i=71,p={placement},c=8,r=1,z=0,C=1,q=2,y={top},w=64,h=16\x1b\\");
            assert!(run(&handles, wire.as_bytes()).is_empty());
            let cursor = pane.parser.lock().grid().cursor;
            assert_eq!((cursor.row, cursor.col), (row - 1, 2), "C=1");
            let images = pane.inline_images.lock();
            assert!(images.len() <= usize::from(4 - first_band));
            let placed = images
                .iter()
                .find(|entry| entry.kitty.unwrap().placement_id == u32::from(placement))
                .unwrap();
            assert_eq!((placed.row, placed.col), (row - 1, 2));
            assert!(Arc::ptr_eq(&upload.bgra, &placed.bgra));
            let mut tag = placed.kitty.unwrap();
            assert_eq!(tag.image_id, 71);
            assert_eq!(tag.show, KittyShow::Anchored { cols: 8, rows: 1 });
            assert_eq!(tag.source_px, (64, 64));
            // Normalize p so only the stored source rectangle can distinguish two bands.
            tag.placement_id = 0;
            if frame == 0 {
                first_frame.push(tag);
            } else {
                assert_eq!(tag, first_frame[usize::from(band - first_band)]);
            }
        }
        assert_eq!(pane.inline_images.lock().len(), usize::from(4 - first_band));
    }
    assert!(run(&handles, b"\x1b_Ga=d,d=I,i=71\x1b\\").is_empty());
    assert!(pane.inline_images.lock().is_empty());
    assert_eq!(run(&handles, b"\x1b_Ga=p,i=71\x1b\\"), b"\x1b_Gi=71;ENOENT:no such image\x1b\\");
    for (index, tag) in first_frame.iter().enumerate() {
        assert!(!first_frame[..index].contains(tag), "distinct source bands must not collapse");
    }
}

/// A number-only query must not decode, store, or disclose whether the requested pixels are valid.
#[test]
fn kitty_number_only_query_never_decodes() {
    use super::super::spawn_pane_tests::counting_worker_handles;
    use crate::app::frame_counters::VtFrameStats;
    let stats = Arc::new(VtFrameStats::default());
    let (pane, handles) = counting_worker_handles(&stats);
    for header in ["a=q", "a=q,I=13"] {
        let wire = format!("\x1b_G{header},s=1,v=1,f=24;AAAA\x1b\\\x1b[c");
        assert_eq!(run(&handles, wire.as_bytes()), b"\x1b[?62;4c");
        assert!(pane.inline_images.lock().is_empty());
        assert_eq!(stats.media.attempts.load(std::sync::atomic::Ordering::Relaxed), 0);
    }
}
