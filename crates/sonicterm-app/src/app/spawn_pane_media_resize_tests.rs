//! A resize while the worker decodes an image: what the section names by cell, its images and its
//! erases, moves with the text just like the images the pane already holds.

use base64::Engine;

use sonicterm_grid::grid::ResizeHost;
use sonicterm_render_model::KittyTag;

use super::super::super::resize_anchors::{CellHolders, HOST};
use super::super::spawn_pane_tests::pane_and_worker_handles;
use super::spawn_pane_media_tests::{png, run};
use super::*;

/// A pane with 10 x 5 px cells whose first row holds 60 letters, and its worker.
fn pane_with_text() -> (super::super::PaneState, PaneVtHandles) {
    let (pane, handles) = pane_and_worker_handles();
    pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
    run(&handles, "a".repeat(60).as_bytes());
    (pane, handles)
}

/// Resize `pane` as its window does.
fn resize(pane: &super::super::PaneState, cols: u16, rows: u16) {
    resize_on(HOST, pane, (cols, rows));
}

/// Resize `pane` to `size` as its window does where `host` is behind it.
fn resize_on(host: ResizeHost, pane: &super::super::PaneState, size: (u16, u16)) {
    CellHolders {
        pane_id: 1,
        viewport: (&mut Default::default(), &mut None),
        selection: &mut None,
        select_anchor: &mut (0, 0),
        search: None,
        copy_mode: &mut None,
        images: &pane.inline_images,
        image_charge: &pane.inline_media_charge,
    }
    .resize_for(host, &mut pane.parser.lock(), size.0, size.1);
}

/// Feed `bytes`, and resize the pane to `size` while the image numbered `during` decodes.
fn run_resized(
    pane: &super::super::PaneState,
    handles: &PaneVtHandles,
    bytes: &str,
    during: usize,
    size: (u16, u16),
) {
    run_resized_on(HOST, pane, handles, bytes, during, &[size]);
}

/// [`run_resized`] where `host` is behind the pane, to each of `sizes` in turn.
fn run_resized_on(
    host: ResizeHost,
    pane: &super::super::PaneState,
    handles: &PaneVtHandles,
    bytes: &str,
    during: usize,
    sizes: &[(u16, u16)],
) {
    let mut decoded = 0;
    process_pane_vt_batch_with(
        handles,
        bytes.as_bytes(),
        None,
        &mut None,
        &mut SyncLatch::default(),
        |event| {
            if decoded == during {
                sizes.iter().for_each(|&size| resize_on(host, pane, size));
            }
            decoded += 1;
            crate::app::media::decode_inline_image(event)
        },
        |_| {},
        Instant::now,
        |_| {},
    );
    assert!(decoded > during, "the resize happened");
}

/// The line and column of every image the pane draws at its anchor.
fn drawn(pane: &super::super::PaneState) -> Vec<(u64, u16)> {
    let images = pane.inline_images.lock();
    let anchored = images.iter().filter(|image| image.draws_at_anchor());
    anchored.map(|image| (image.scroll_mark + u64::from(image.row), image.col)).collect()
}

/// A kitty image of one cell at zero-based `row` and `col` that leaves the cursor where it is.
fn kitty_at(row: u16, col: u16, keys: &str) -> String {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let (row, col) = (row + 1, col + 1);
    format!("\x1b[{row};{col}H\x1b_Ga=T,f=100,q=2,c=1,r=1,C=1,{keys};{payload}\x1b\\")
}

const SIXEL: &str = "\x1bPq#1~~-~~\x1b\\";

/// An image lands beside its text whichever protocol sent it, and so does a placement that waited for
/// the image before it.
#[test]
fn an_image_decoded_during_a_resize_lands_beside_its_text() {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let iterm2 = format!("\x1b[4;6H\x1b]1337;File=inline=1:{payload}\x07");
    for image in [&format!("\x1b[4;6H{SIXEL}"), &iterm2, &kitty_at(3, 5, "i=4")] {
        let (pane, handles) = pane_with_text();
        run_resized(&pane, &handles, image, 0, (40, 24));
        // The letters take two rows of 40 columns, so everything below them is one line further down.
        assert_eq!(drawn(&pane), [(4, 5)], "{image:?}");
        resize(&pane, 80, 24);
        assert_eq!(drawn(&pane), [(3, 5)], "{image:?}");
    }
    let (pane, handles) = pane_with_text();
    run(&handles, kitty_at(1, 0, "i=4").as_bytes());
    let place = kitty_at(2, 1, "i=5") + "\x1b[4;6H\x1b_Ga=p,i=4,p=9,C=1,q=2\x1b\\";
    run_resized(&pane, &handles, &place, 0, (40, 24));
    assert_eq!(drawn(&pane), [(2, 0), (3, 1), (4, 5)]);
}

/// An erase that waits for the next image removes the images whose cells it named, not the ones that
/// moved into those rows.
#[test]
fn an_erase_that_waits_during_a_resize_takes_its_own_images() {
    let (pane, handles) = pane_with_text();
    run(&handles, (kitty_at(1, 0, "i=1") + &kitty_at(3, 0, "i=2")).as_bytes());
    // The erase starts on the row between the two images.
    let erase = "\x1b[3;1H\x1b[J".to_owned() + &kitty_at(6, 2, "i=3");
    run_resized(&pane, &handles, &erase, 0, (40, 24));
    assert_eq!(drawn(&pane), [(2, 0), (7, 2)]);
    // An erase in the same section as the image it removes, which decodes during the resize.
    let (pane, handles) = pane_with_text();
    let frame = kitty_at(2, 0, "i=1") + "\x1b[3;1H\x1b[J" + &kitty_at(5, 0, "i=2");
    run_resized(&pane, &handles, &frame, 0, (40, 24));
    assert_eq!(drawn(&pane), [(6, 0)]);
    // One that is still waiting when the next section is parsed, after the resize.
    let (pane, handles) = pane_with_text();
    run(&handles, (kitty_at(1, 0, "i=1") + &kitty_at(3, 0, "i=2")).as_bytes());
    let sections = format!("\x1b[8;1H{SIXEL}\x1b[3;1H\x1b[J\x1b[c\x1b[9;1H{SIXEL}");
    run_resized(&pane, &handles, &sections, 1, (40, 24));
    assert_eq!(drawn(&pane), [(2, 0), (9, 0)]);
}

/// A row that is cut while its image decodes takes the image with it. A kitty image keeps its data, so a
/// program can place it again.
#[test]
fn an_image_whose_row_was_cut_while_it_decoded_never_shows() {
    let (pane, handles) = pane_with_text();
    let image = kitty_at(10, 0, "i=1") + "\x1b[H";
    run_resized(&pane, &handles, &image, 0, (80, 5));
    resize(&pane, 80, 24);
    assert_eq!(drawn(&pane), []);
    run(&handles, b"\x1b[3;1H\x1b_Ga=p,i=1,q=2,C=1\x1b\\");
    assert_eq!(drawn(&pane), [(2, 0)]);
}

/// An erase whose last rows were cut ends with the rows its own screen has left. The other screen counts its
/// lines from far below, and its images stay.
#[test]
fn an_erase_cut_by_a_resize_stays_on_its_screen() {
    let (pane, handles) = pane_with_text();
    let covered = "\x1b[?1049h".to_owned() + &kitty_at(1, 0, "i=7") + "\x1b[?1049l";
    run(&handles, covered.as_bytes());
    run(&handles, kitty_at(2, 0, "i=8").as_bytes());
    let repaint = "\x1b[2J".to_owned() + &kitty_at(4, 0, "i=9") + "\x1b[H";
    run_resized(&pane, &handles, &repaint, 0, (80, 10));
    let ids = |pane: &super::super::PaneState| {
        let images = pane.inline_images.lock();
        images.iter().filter_map(|image| Some(image.kitty?.image_id)).collect::<Vec<_>>()
    };
    assert_eq!(ids(&pane), [7, 9], "only the image on the erased screen went");
    // Cut twice, once by each resize of a drag.
    run(&handles, kitty_at(2, 0, "i=8").as_bytes());
    let mut sizes = [(80, 8), (60, 6)].into_iter();
    process_pane_vt_batch_with(
        &handles,
        repaint.as_bytes(),
        None,
        &mut None,
        &mut SyncLatch::default(),
        |event| {
            sizes.by_ref().for_each(|(cols, rows)| resize(&pane, cols, rows));
            crate::app::media::decode_inline_image(event)
        },
        |_| {},
        Instant::now,
        |_| {},
    );
    assert_eq!(ids(&pane), [7, 9]);
}

/// After a full row the cursor is past its last cell, and an erase from there takes nothing of that row,
/// also once the row is wider.
#[test]
fn an_erase_from_past_a_full_row_leaves_the_image_on_it() {
    let (pane, handles) = pane_and_worker_handles();
    pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
    resize(&pane, 4, 24);
    run(&handles, kitty_at(0, 3, "i=1").as_bytes());
    let erase = "\x1b[1;1Habcd\x1b[J".to_owned() + &kitty_at(5, 1, "i=2");
    run_resized(&pane, &handles, &erase, 0, (9, 24));
    assert_eq!(drawn(&pane), [(0, 3), (5, 1)]);
    // Narrower, the row wraps, and the image goes with the last letter.
    resize(&pane, 4, 24);
    run_resized(&pane, &handles, &erase, 0, (2, 24));
    assert_eq!(drawn(&pane), [(1, 1), (6, 1)]);
}

/// An image to the right of a line's text keeps its distance to the text, so it is back at its column when
/// the pane is as wide as before.
#[test]
fn an_image_right_of_the_text_returns_to_its_column() {
    let (pane, handles) = pane_with_text();
    let images = kitty_at(0, 70, "i=1") + &kitty_at(2, 60, "i=2");
    run(&handles, images.as_bytes());
    resize(&pane, 40, 24);
    // The letters take two rows of 40 columns, of which the second one is half full.
    assert_eq!(drawn(&pane), [(1, 30), (3, 60)]);
    resize(&pane, 80, 24);
    assert_eq!(drawn(&pane), [(0, 70), (2, 60)]);
}

/// Every image `pane` holds, with all that a kitty command names it by, how it is shown, and the cell it is
/// drawn at if it has one.
fn stored(pane: &super::super::PaneState) -> Vec<(Option<KittyTag>, Option<(u64, u16)>)> {
    let images = pane.inline_images.lock();
    let mut stored: Vec<_> = images
        .iter()
        .map(|image| {
            let cell = (image.scroll_mark.wrapping_add(image.row.into()), image.col);
            (image.kitty, image.draws_at_anchor().then_some(cell))
        })
        .collect();
    stored.sort_by_cached_key(|entry| format!("{entry:?}"));
    stored
}

/// Screens of `cols` columns with each kind of place a cell can be: in text, on the padding before a wide
/// character that wrapped, in a blank end, on a row that a line continues on, in a prompt that its shell
/// draws again, and on the alternate screen. Four rows each.
const SCREENS: [(u16, &str); 5] = [
    (8, "\x1b[?1049habcdefghij\r\nx"),
    (4, "abc中de\r\nx"),
    (8, "\r\nabcdefghijk\r\n z"),
    (4, "abcd\r\nef\r\n中文"),
    (8, "out\r\n\x1b]133;A\x07$ \x1b]133;B\x07echo"),
];

const SIZES: [(u16, u16); 7] = [(1, 9), (2, 6), (3, 3), (4, 2), (6, 4), (8, 5), (20, 4)];

/// What is left after `bytes`, whose last image decodes during the resize, is what is left when all of it was
/// stored first. So it never matters how long an image takes to decode.
fn assert_decode_time_does_not_matter(before: &str, bytes: &str, during: usize) {
    for ((cols, text), size) in SCREENS.iter().flat_map(|screen| SIZES.map(|size| (*screen, size)))
    {
        for host in [ResizeHost::Pty, ResizeHost::Console] {
            let bytes = format!("{bytes}\x1b8");
            let sizes = [size, (cols, 4)];
            // Stored first, during the first resize, and during both.
            let [early, late, latest] = [0, 1, 2].map(|in_flight| {
                let (pane, handles) = pane_and_worker_handles();
                pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
                resize(&pane, cols, 4);
                run(&handles, format!("{text}\x1b7{before}\x1b8").as_bytes());
                if in_flight == 0 {
                    run(&handles, bytes.as_bytes());
                } else {
                    run_resized_on(host, &pane, &handles, &bytes, during, &sizes[..in_flight]);
                }
                let mut seen = vec![stored(&pane)];
                for &size in &sizes[in_flight..] {
                    resize_on(host, &pane, size);
                    seen.push(stored(&pane));
                }
                seen
            });
            let context = format!("{text:?} {cols} -> {size:?} on {host:?}: {bytes:?}");
            assert_eq!(late, early[1..], "{context}");
            assert_eq!(latest, early[2..], "{context}");
        }
    }
}

/// An image lands at the same cell, or loses its place to the same cut, whenever it is decoded.
#[test]
fn an_image_lands_at_the_same_cell_whenever_it_is_decoded() {
    for (row, col) in (0..4).flat_map(|row| (0..8).map(move |col| (row, col))) {
        assert_decode_time_does_not_matter("", &kitty_at(row, col, "i=1"), 0);
    }
}

/// An erase that waits for an image removes the images it would have removed at once, with an image on each
/// cell of the screen and the erase from and up to each of them.
#[test]
fn an_erase_removes_the_same_images_whenever_it_is_applied() {
    let cells = || (0..4_u16).flat_map(|row| (0..8_u16).map(move |col| (row, col)));
    let images: String =
        cells().map(|(row, col)| kitty_at(row, col, &format!("i={}", 1 + row * 8 + col))).collect();
    let last = kitty_at(2, 1, "i=99");
    for erase in ["\x1b[2J", "\x1b_Ga=d,d=A\x1b\\", "\x1b_Ga=d,d=a\x1b\\"] {
        assert_decode_time_does_not_matter(&images, &format!("{erase}{last}"), 0);
        // The image before the erase decodes during the resize and goes with the others.
        let both = kitty_at(1, 1, "i=98") + erase + &last;
        assert_decode_time_does_not_matter(&images, &both, 0);
    }
    for (row, col) in cells() {
        for mode in [0, 1] {
            let erase = format!("\x1b[{};{}H\x1b[{mode}J{last}", row + 1, col + 1);
            assert_decode_time_does_not_matter(&images, &erase, 0);
        }
    }
}

/// The last line that a waiting erase is about goes on in a second row, and so does the image on it.
#[test]
fn an_erase_takes_an_image_that_moved_to_the_next_row() {
    let (pane, handles) = pane_and_worker_handles();
    pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
    resize(&pane, 8, 2);
    run(&handles, (kitty_at(1, 6, "i=1") + "\x1b[2;1Habcdefgh").as_bytes());
    let erase = "\x1b_Ga=d,d=A\x1b\\".to_owned() + &kitty_at(0, 0, "i=2") + "\x1b[H";
    run_resized(&pane, &handles, &erase, 0, (4, 4));
    assert_eq!(drawn(&pane), [(0, 0)]);
}

/// Whatever a program asks of a kitty image, it gets the same when the pane is resized meanwhile: one it only
/// stores, shows at the cursor or shows through placeholders, with an id, a number or no name at all, one
/// that is refused, and a placement or delete of one that is there. An erase around it takes the same images.
/// None of these moves the cursor, as output after one that does is only read once its image is stored.
#[test]
fn every_kitty_command_does_the_same_during_a_resize() {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let kitty = |keys: &str| format!("\x1b_Gq=2,{keys}\x1b\\");
    let sent = |keys: &str| kitty(&format!("f=100,c=1,r=1,C=1,{keys};{payload}"));
    // One drawn, one stored, one behind placeholders, one without a name, one numbered.
    let before = kitty_at(0, 2, "i=1")
        + &sent("a=t,i=2")
        + &sent("a=T,U=1,i=3,p=5")
        + &kitty_at(2, 1, "p=0")
        + &kitty_at(3, 0, "I=8");
    let commands = [
        sent("a=t,i=9"),
        sent("a=t"),
        sent("a=t,I=8"),
        sent("a=t,i=1"),
        sent("a=t,U=1,i=9"),
        sent("a=T,i=9,p=3"),
        sent("a=T"),
        sent("a=T,I=8"),
        sent("a=T,i=1"),
        sent("a=T,U=1,i=9,p=3"),
        sent("a=T,U=1"),
        sent("a=T,U=1,i=1"),
        sent("a=q,i=9"),
        kitty("a=T,f=100,C=1,i=9;AAAA"),
        kitty("a=t,f=100;AAAA"),
        kitty("a=p,i=1,p=4,C=1"),
        kitty("a=p,i=2,C=1"),
        kitty("a=p,U=1,i=1,p=4"),
        kitty("a=p,U=1,i=2,p=4"),
        kitty("a=p,I=8,p=4,C=1"),
        kitty("a=p,i=77,C=1"),
        kitty("a=d,d=i,i=1"),
        kitty("a=d,d=I,i=1"),
        kitty("a=d,d=I,i=3"),
    ];
    let other = kitty_at(1, 0, "i=50");
    for command in &commands {
        for (row, col) in [(1, 1), (2, 6), (4, 2)] {
            let command = format!("\x1b[{row};{col}H{command}");
            for erase in ["", "\x1b[2;1H\x1b[J", "\x1b_Ga=d,d=A\x1b\\"] {
                let first = format!("{command}{erase}{other}");
                assert_decode_time_does_not_matter(&before, &first, 0);
                let second = format!("{other}{command}{erase}");
                assert_decode_time_does_not_matter(&before, &second, 0);
            }
        }
    }
}
