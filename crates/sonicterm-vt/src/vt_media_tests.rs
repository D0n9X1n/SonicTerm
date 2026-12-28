//! Which erases reach the host, and which images each one covers.

use super::*;

/// The erases `bytes` raised.
fn erases(parser: &mut Parser, bytes: &[u8]) -> Vec<ImageErase> {
    parser
        .advance(bytes)
        .into_iter()
        .filter_map(|event| match event {
            VtEvent::ImagesErased(erase) => Some(erase),
            _ => None,
        })
        .collect()
}

/// A 20 x 10 parser on 10 x 5 px cells that has received an image.
fn parser_with_image() -> Parser {
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(20, 10), None, CaptureStagingPool::new());
    parser.set_cell_pixel_size(10.0, 5.0);
    parser.advance(b"\x1b_Ga=p,i=1,C=1\x1b\\");
    parser
}

/// An erase costs a program that never sent an image no event; after one, each erase is one event,
/// an equal erase adds none until another image arrives, and one that clears no row adds none.
#[test]
fn an_erase_is_announced_once_and_only_when_images_can_exist() {
    let mut text = Parser::new(Grid::new(20, 10));
    assert!(erases(&mut text, b"\n\x1b[J\x1b[1J\x1b[2J\x1b[3J\x1bc").is_empty());

    let mut parser = parser_with_image();
    assert_eq!(erases(&mut parser, b"\x1b[J").len(), 1);
    assert_eq!(erases(&mut parser, b"\x1b[1J").len(), 1);
    assert_eq!(erases(&mut parser, b"\x1b[2J\x1b[2J\x1b[H\x1b[2J").len(), 1);
    assert_eq!(erases(&mut parser, b"\x1b[3;3H\x1b[J\x1bc").len(), 2);
    assert!(erases(&mut parser, b"\x1b[3J").is_empty(), "nothing has scrolled off");
    assert!(erases(&mut parser, b"\x1b[7J\x1b[2K\x1b[3X\x1b[2P").is_empty());
    let repaints = b"\x1b[Htext\x1b[2J".repeat(1000);
    assert_eq!(erases(&mut parser, &repaints).len(), 0, "the reset erased the same rows");
    parser.advance(b"\x1b_Ga=p,i=1,C=1\x1b\\");
    assert_eq!(erases(&mut parser, &repaints).len(), 1, "a later image can be there again");
    parser.advance(b"\x1b[10;1H\n");
    assert_eq!(erases(&mut parser, b"\x1b[3J").len(), 1);
    assert!(erases(&mut parser, b"\x1b[?1049h\x1b[3J").is_empty(), "no history there");
}

/// The size of an image that gives no box comes from its pixels, and rows below the screen or
/// columns past its right edge do not keep an image whose shown part was erased.
#[test]
fn an_image_is_judged_by_the_cells_it_shows() {
    let mut parser = parser_with_image();
    let [below] = erases(&mut parser, b"\x1b[4;3H\x1b[J")[..] else { panic!("one erase") };
    assert_eq!(below.scope(), EraseScope::Text);
    assert!(below.covers((3, 2, 0), (0, 0), (20, 10)));
    assert!(below.covers((5, 0, 0), (40, 40), (1, 1)), "cut off at the right and bottom edge");
    assert!(!below.covers((3, 1, 0), (1, 1), (1, 1)), "left of the cursor");
    assert!(!below.covers((2, 5, 0), (1, 9), (1, 1)), "starts above");
    assert!(!below.covers((5, 0, 1 << 40), (1, 1), (1, 1)), "another screen's line");

    let [above] = erases(&mut parser, b"\x1b[1J")[..] else { panic!("one erase") };
    // 20 x 10 px is two columns and two rows.
    assert!(above.covers((2, 1, 0), (0, 0), (20, 10)), "ends on the cursor's cell");
    assert!(!above.covers((2, 2, 0), (0, 0), (20, 10)), "ends one column after it");
    assert!(!above.covers((3, 0, 0), (0, 0), (20, 10)), "ends one row below it");
    // An empty box or image size falls back to the anchor cell instead of failing.
    assert!(above.covers((0, 0, 0), (0, 0), (0, 0)));
    assert!(!above.covers((u16::MAX, u16::MAX, u64::MAX), (u32::MAX, u32::MAX), (1, 1)));
}

/// kitty's delete of all visible placements reaches the host as an erase of the screen, not as a
/// kitty command, and still ends an upload in progress; other deletes stay commands.
#[test]
fn deleting_all_visible_placements_is_an_erase() {
    for (wire, scope) in [
        ("a=d", EraseScope::KittyPlacements),
        ("a=d,i=4", EraseScope::KittyPlacements),
        ("a=d,d=a", EraseScope::KittyPlacements),
        ("a=d,d=A,q=2", EraseScope::KittyPlacementsAndData),
    ] {
        let mut parser = parser_with_image();
        parser.advance(b"\x1b_Ga=t,i=7,m=1;AAAA\x1b\\");
        let events = parser.advance(format!("\x1b_G{wire}\x1b\\").as_bytes());
        let [VtEvent::ImagesErased(erase)] = &events[..] else { panic!("{wire}: {events:?}") };
        assert_eq!(erase.scope(), scope, "{wire}");
        assert!(erase.covers((9, 19, 0), (1, 1), (1, 1)));
        assert_eq!(parser.live_capture_count(), 0, "{wire} ends the open upload");
    }
    let mut parser = parser_with_image();
    let events = parser.advance(b"\x1b_Ga=d,d=i,i=1\x1b\\\x1b_Ga=d,d=z,z=1\x1b\\");
    assert!(events.iter().all(|event| matches!(event, VtEvent::Media(_))), "{events:?}");
}
