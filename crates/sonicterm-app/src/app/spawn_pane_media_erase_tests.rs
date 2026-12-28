//! Erasing the screen and kitty's delete-all, through the production worker path: which images go,
//! which stay, and that a program that repaints never shows a frame without its image.

use base64::Engine;
use sonicterm_render_model::KittyShow;

use super::super::spawn_pane_tests::pane_and_worker_handles;
use super::spawn_pane_media_tests::{png, run};
use super::*;

/// A pane with 10 x 5 px cells and its worker.
fn pane_with_cells() -> (super::super::PaneState, PaneVtHandles) {
    let (pane, handles) = pane_and_worker_handles();
    pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
    (pane, handles)
}

/// A kitty image of 8 x 3 cells drawn at zero-based `row` and `col`, with the given extra keys.
fn kitty_at(row: u16, col: u16, keys: &str) -> String {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let (row, col) = (row + 1, col + 1);
    format!("\x1b[{row};{col}H\x1b_Ga=T,f=100,q=2,c=8,r=3,{keys};{payload}\x1b\\")
}

/// The anchor row and column of every image the pane draws at its anchor.
fn drawn(pane: &super::super::PaneState) -> Vec<(u16, u16)> {
    let images = pane.inline_images.lock();
    images
        .iter()
        .filter(|image| image.draws_at_anchor())
        .map(|image| (image.row, image.col))
        .collect()
}

/// A 2 x 12 px Sixel, which covers rows 0..=2 of 5 px cells and one column.
const SIXEL: &str = "\x1bPq#1~~-~~\x1b\\";

/// `clear` removes images of every protocol from the screen, and the pane stops paying for them.
#[test]
fn erasing_the_screen_removes_its_images_and_their_memory() {
    let payload = base64::engine::general_purpose::STANDARD.encode(png());
    let iterm2 = format!("\x1b]1337;File=inline=1:{payload}\x07");
    for image in [SIXEL, &iterm2, &kitty_at(0, 0, "i=5"), &kitty_at(4, 2, "C=1")] {
        for clear in ["\x1b[H\x1b[2J", "\x1b[H\x1b[J", "\x1b[24;80H\x1b[1J", "\x1bc"] {
            let (pane, handles) = pane_with_cells();
            run(&handles, image.as_bytes());
            assert_eq!(pane.inline_images.lock().len(), 1);
            assert!(pane.inline_media_charge.lock().pool().bytes() > 0);
            run(&handles, clear.as_bytes());
            assert!(pane.inline_images.lock().is_empty(), "{image:?} after {clear:?}");
            let retained = super::super::super::retention::measure_pane(&pane).unwrap();
            assert_eq!(retained.inline_media.bytes, 0, "{image:?} after {clear:?}");
        }
    }
}

/// An erase of part of the screen removes the images it clears whole and keeps the others: a prompt
/// that erases below itself never takes the image above it, or the one it stands beside.
#[test]
fn a_partial_erase_removes_only_the_images_it_clears() {
    let cases: [(&str, &[(u16, u16)]); 8] = [
        // Below row 10: the image at row 12 goes, the ones that start above stay.
        ("\x1b[11;1H\x1b[J", &[(2, 0), (8, 20)]),
        // Right of the last row of the image at row 8, as after an image without a line feed.
        ("\x1b[11;29H\x1b[J", &[(2, 0), (8, 20)]),
        // From the top left cell of the image at row 8.
        ("\x1b[9;21H\x1b[J", &[(2, 0)]),
        // One column to the right of it, which leaves a column of the image.
        ("\x1b[9;22H\x1b[J", &[(2, 0), (8, 20)]),
        // Above, through the bottom right cell of the image at row 2.
        ("\x1b[5;8H\x1b[1J", &[(8, 20), (12, 0)]),
        // One column short of it.
        ("\x1b[5;7H\x1b[1J", &[(2, 0), (8, 20), (12, 0)]),
        // Erasing a line or the history is no erase of these rows.
        ("\x1b[3;1H\x1b[2K", &[(2, 0), (8, 20), (12, 0)]),
        ("\x1b[3J", &[(2, 0), (8, 20), (12, 0)]),
    ];
    for (erase, kept) in cases {
        let (pane, handles) = pane_with_cells();
        let images = kitty_at(2, 0, "i=1") + &kitty_at(8, 20, "i=2") + &kitty_at(12, 0, "i=3");
        run(&handles, images.as_bytes());
        run(&handles, erase.as_bytes());
        assert_eq!(drawn(&pane), kept, "{erase:?}");
    }
}

/// An image in history stays when the screen is erased and goes when the history is; one that is
/// partly on the screen goes with the screen and stays when only the history goes.
#[test]
fn images_in_history_stay_until_their_rows_go() {
    let scrolled = |lines: usize| {
        let (pane, handles) = pane_with_cells();
        run(&handles, kitty_at(0, 0, "i=1").as_bytes());
        run(&handles, format!("\x1b[24;1H{}", "\n".repeat(lines)).as_bytes());
        (pane, handles)
    };
    let (pane, handles) = scrolled(3);
    run(&handles, b"\x1b[2J");
    assert_eq!(drawn(&pane).len(), 1, "every row of the image is in history");
    run(&handles, b"\x1b[3J");
    assert!(drawn(&pane).is_empty());

    let (pane, handles) = scrolled(2);
    run(&handles, b"\x1b[3J");
    assert_eq!(drawn(&pane).len(), 1, "one row of the image is on the screen");
    run(&handles, b"\x1b[2J");
    assert!(drawn(&pane).is_empty());
}

/// An erase on the alternate screen leaves the primary screen's images, and the other way round
/// each screen erases its own.
#[test]
fn an_erase_stays_on_its_own_screen() {
    let (pane, handles) = pane_with_cells();
    run(&handles, kitty_at(3, 0, "i=1").as_bytes());
    run(&handles, b"\x1b[?1049h");
    run(&handles, kitty_at(6, 0, "i=2").as_bytes());
    for history in ["\x1b[3J", "\x1b[2J"] {
        run(&handles, history.as_bytes());
    }
    assert_eq!(drawn(&pane), [(3, 0)], "the alternate screen erased its own image");
    run(&handles, b"\x1b[?1049l");
    assert_eq!(drawn(&pane), [(3, 0)]);
    run(&handles, b"\x1b[2J");
    assert!(drawn(&pane).is_empty());
}

/// A program that erases and redraws its image every frame holds one image, and the old one stays
/// until the new one is decoded, so no frame between them is without an image.
#[test]
fn a_repaint_swaps_its_image_without_a_gap() {
    let (pane, handles) = pane_with_cells();
    let frame = |keys: &str| format!("\x1b[2J{}", kitty_at(1, 1, keys));
    run(&handles, format!("\x1b[?1049h{}", frame("C=1")).as_bytes());
    // The first frame has a reply between the erase and the image, which ends the worker's section.
    let frames = ["\x1b[2J\x1b[c".to_owned() + &kitty_at(1, 1, "C=1"), frame("i=7"), frame("C=1")];
    for bytes in frames {
        let mut held_at_decode = Vec::new();
        process_pane_vt_batch_with(
            &handles,
            bytes.as_bytes(),
            None,
            &mut None,
            &mut SyncLatch::default(),
            |event| {
                held_at_decode.push(pane.inline_images.lock().len());
                super::super::super::media::decode_inline_image(event)
            },
            |_| {},
            Instant::now,
            |_| {},
        );
        assert_eq!(held_at_decode, [1], "the old image is held while the new one decodes");
        assert_eq!(drawn(&pane), [(1, 1)], "and is gone once it is stored");
    }
}

/// Images drawn before and after an erase in one read are told apart, whatever the protocol.
#[test]
fn an_erase_takes_only_the_images_before_it() {
    let (pane, handles) = pane_with_cells();
    let stream = format!("{SIXEL}{}\x1b[H\x1b[2J\x1b[6;1H{SIXEL}", kitty_at(8, 0, "i=1"));
    run(&handles, stream.as_bytes());
    assert_eq!(drawn(&pane), [(5, 0)]);
}

/// kitty's delete without a selector and `d=a` remove the placements on the screen and keep the
/// data, so the image can be placed again; `d=A` frees it. Virtual placements, uploads, Sixel images
/// and placements in history stay.
#[test]
fn kitty_delete_all_removes_the_visible_placements() {
    for (wire, kept_data) in [("a=d", true), ("a=d,d=a", true), ("a=d,d=A", false)] {
        let (pane, handles) = pane_with_cells();
        run(&handles, kitty_at(0, 0, "i=9").as_bytes());
        run(&handles, format!("\x1b[24;1H{}", "\n".repeat(3)).as_bytes());
        for keys in ["i=1", "i=2", "U=1,i=3", "p=4"] {
            run(&handles, kitty_at(5, 0, keys).as_bytes());
        }
        run(&handles, b"\x1b_Ga=p,i=1,p=2,q=2,c=1,r=1\x1b\\");
        run(&handles, format!("\x1b[1;1H{SIXEL}").as_bytes());
        assert!(run(&handles, format!("\x1b_G{wire}\x1b\\").as_bytes()).is_empty());
        let mut left: Vec<_> = {
            let images = pane.inline_images.lock();
            images.iter().map(|image| image.kitty.map(|tag| (tag.image_id, tag.show))).collect()
        };
        left.sort_by_key(|entry| entry.map(|(image_id, _)| image_id));
        let anchored = KittyShow::Anchored { cols: 8, rows: 3 };
        let mut expected = vec![None];
        if kept_data {
            expected.extend([Some((1, KittyShow::Upload)), Some((2, KittyShow::Upload))]);
        }
        expected.push(Some((3, KittyShow::Virtual { cols: 8, rows: 3 })));
        expected.push(Some((9, anchored)));
        assert_eq!(left, expected, "{wire}");
        let replies = run(&handles, b"\x1b_Ga=p,i=1,c=1,r=1\x1b\\");
        let expected = if kept_data { ";OK" } else { ";ENOENT" };
        assert!(String::from_utf8_lossy(&replies).contains(expected), "{wire}: {replies:?}");
    }
}

/// An erase inside a synchronized update stays behind the text it belongs to: the list without the
/// image is not lent to a frame that still draws the text from before the update.
#[test]
fn an_erase_waits_for_its_synchronized_update() {
    let (mut pane, handles) = pane_with_cells();
    run(&handles, kitty_at(1, 1, "i=1").as_bytes());
    pane.activate_display();
    let view = std::sync::Arc::clone(pane.display_view().unwrap());
    run(&handles, b"\x1b[?2026h\x1b[2J");
    let erased = pane.inline_images.try_snapshot().unwrap();
    assert!(erased.is_empty());
    assert!(!erased.compatible_with(&view), "the old text would show without its image");
}

/// The Clear Scrollback action removes the images `CSI 3 J` would, with their memory: those whose
/// rows all scrolled into history. One that still shows a row on the screen stays.
#[test]
fn clearing_the_scrollback_removes_the_images_in_it() {
    for (lines, kept) in [(3, 0), (2, 1)] {
        let pool = crate::app::media::InlineMediaPool::new();
        let mut app =
            crate::app::App::new(Default::default(), Default::default(), Default::default())
                .with_inline_media_pool(std::sync::Arc::clone(&pool));
        app.__test_seed_tab("main");
        let window = app.registry.main_window_id.unwrap();
        let pane_id = app.registry.windows[&window].tab_states[0].active_pane;
        let pane = app.registry.pane(pane_id).unwrap();
        pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
        let rows = pane.parser.lock().grid().rows;
        let handles = PaneVtHandles::from_pane_state(pane);
        run(&handles, kitty_at(0, 0, "i=1").as_bytes());
        run(&handles, format!("\x1b[{rows};1H{}", "\n".repeat(lines)).as_bytes());
        assert_eq!(drawn(app.registry.pane(pane_id).unwrap()).len(), 1);
        assert!(pool.bytes() > 0);
        let clear = sonicterm_cfg::keymap::Action::ClearScrollback;
        assert!(app.run_action_for_window(&clear, window));
        let pane = app.registry.pane(pane_id).unwrap();
        assert_eq!(drawn(pane).len(), kept, "{lines} rows scrolled");
        assert_eq!(pool.bytes() > 0, kept > 0, "the charge follows the images");
        let retained = super::super::super::retention::measure_pane(pane).unwrap();
        assert_eq!(retained.inline_media.bytes > 0, kept > 0);
    }
}

/// An image that was still being decoded when the scrollback was cleared goes with the next output,
/// when it was drawn in the rows that were dropped.
#[test]
fn clearing_the_scrollback_reaches_an_image_still_being_decoded() {
    let (pane, handles) = pane_with_cells();
    let mut cleared = None;
    process_pane_vt_batch_with(
        &handles,
        kitty_at(0, 0, "i=1").as_bytes(),
        None,
        &mut None,
        &mut SyncLatch::default(),
        |event| {
            let mut parser = pane.parser.lock();
            let _ = parser.advance(format!("\x1b[24;1H{}", "\n".repeat(3)).as_bytes());
            cleared = parser.clear_scrollback();
            drop(parser);
            super::super::super::media::decode_inline_image(event)
        },
        |_| {},
        Instant::now,
        |_| {},
    );
    assert!(cleared.is_some());
    run(&handles, b"$ ");
    assert!(drawn(&pane).is_empty(), "the image's rows are gone");
}
