//! Answers to XTGETTCAP, DECRQSS, the device attributes and the size queries.
use crate::vt::{CaptureStagingPool, Parser};
use sonicterm_grid::grid::Grid;

fn parser(cols: u16, rows: u16) -> Parser {
    Parser::new_with_staging_pool(Grid::new(cols, rows), None, CaptureStagingPool::new())
}

/// Feed `query` as the VT worker does, resuming after each reply, and return every reply byte.
fn reply_to(parser: &mut Parser, query: &[u8]) -> String {
    let mut reply = Vec::new();
    let mut rest = query;
    while !rest.is_empty() {
        let (consumed, _, bytes) = parser.advance_with_replies(rest);
        assert!(consumed > 0, "the parser makes progress on {query:?}");
        reply.extend(bytes);
        rest = &rest[consumed..];
    }
    String::from_utf8(reply).unwrap()
}

fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02X}")).collect()
}

/// Every capability in the table answers with its value; one without a value answers by name.
#[test]
fn xtgettcap_answers_the_known_capabilities() {
    let mut parser = parser(8, 2);
    for (name, value) in [
        ("TN", Some("xterm-256color")),
        ("name", Some("xterm-256color")),
        ("Co", Some("256")),
        ("colors", Some("256")),
        ("RGB", Some("8/8/8")),
        ("Tc", None),
        ("bce", None),
        ("Su", None),
        ("Ms", Some("\x1b]52;%p1%s;%p2%s\x1b\\")),
        ("Se", Some("\x1b[0 q")),
        ("Ss", Some("\x1b[%p1%d q")),
        ("Smulx", Some("\x1b[4:%p1%dm")),
        ("Setulc", Some("\x1b[58:2:%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm")),
    ] {
        let value = value.map_or_else(String::new, |value| format!("={}", hex(value)));
        assert_eq!(
            reply_to(&mut parser, format!("\x1bP+q{}\x1b\\", hex(name)).as_bytes()),
            format!("\x1bP1+r{}{value}\x1b\\", hex(name)),
            "{name}"
        );
    }
}

/// Neovim asks for `Ms` in lower-case hex and reads the reply's name as it sent it.
#[test]
fn xtgettcap_reads_either_hex_case_and_repeats_the_name_as_sent() {
    let mut parser = parser(8, 2);
    assert_eq!(
        reply_to(&mut parser, b"\x1bP+q4d73\x1b\\"),
        format!("\x1bP1+r4d73={}\x1b\\", hex("\x1b]52;%p1%s;%p2%s\x1b\\"))
    );
}

/// Several names get one answer each, in order. An unknown name answers `0`, and text that is not
/// hexadecimal is never sent back.
#[test]
fn xtgettcap_refuses_unknown_and_malformed_names() {
    let mut parser = parser(8, 2);
    assert_eq!(
        reply_to(&mut parser, b"\x1bP+q436F;6B6263;x\nq;5\x1b\\"),
        "\x1bP1+r436F=323536\x1b\\\x1bP0+r6B6263\x1b\\\x1bP0+r\x1b\\\x1bP0+r\x1b\\"
    );
    assert_eq!(reply_to(&mut parser, b"\x1bP+q\x1b\\"), "\x1bP0+r\x1b\\");
    assert_eq!(reply_to(&mut parser, b"\x1bP1+q436F\x1b\\"), "\x1bP0+r\x1b\\", "a parameter");
    assert_eq!(parser.grid().cursor.col, 0, "nothing is printed");
}

/// A request past the bound is refused once and whole, whatever valid names it starts with, and a
/// request of the shortest names still answers within one reply batch.
#[test]
fn xtgettcap_bounds_the_request() {
    let mut parser = parser(8, 2);
    let names = "436F;".repeat(100_000);
    assert_eq!(reply_to(&mut parser, format!("\x1bP+q{names}\x1b\\").as_bytes()), "\x1bP0+r\x1b\\");
    let reply = reply_to(&mut parser, format!("\x1bP+q{}\x1b\\", "4D73;".repeat(51)).as_bytes());
    assert!(reply.len() < 32 * 1024, "{} bytes", reply.len());
    assert_eq!(reply_to(&mut parser, b"\x1bP+q436F\x1b\\"), "\x1bP1+r436F=323536\x1b\\");
}

/// A cancelled request answers nothing, and the next one is unaffected.
#[test]
fn a_cancelled_capability_request_is_silent() {
    let mut parser = parser(8, 2);
    assert_eq!(reply_to(&mut parser, b"\x1bP+q436F\x18\x1b\\"), "");
    assert_eq!(reply_to(&mut parser, b"\x1bP+q436F\x1b[m\x1b\\"), "");
    assert_eq!(reply_to(&mut parser, b"\x1bP+q436F\x1b\\"), "\x1bP1+r436F=323536\x1b\\");
}

/// Vim asks for the cursor style before it changes it: the program's own request is reported, and
/// 0, the configured cursor, while there is none.
#[test]
fn decrqss_reports_the_cursor_style() {
    let mut parser = parser(8, 2);
    let query = b"\x1bP$q q\x1b\\";
    assert_eq!(reply_to(&mut parser, query), "\x1bP1$r0 q\x1b\\");
    for style in 1..=6 {
        parser.advance(format!("\x1b[{style} q").as_bytes());
        assert_eq!(reply_to(&mut parser, query), format!("\x1bP1$r{style} q\x1b\\"));
    }
    parser.advance(b"\x1b[0 q");
    assert_eq!(reply_to(&mut parser, query), "\x1bP1$r0 q\x1b\\");
}

/// The margins are reported one-based, and as the whole screen while none are set.
#[test]
fn decrqss_reports_the_scroll_region() {
    let mut parser = parser(8, 24);
    assert_eq!(reply_to(&mut parser, b"\x1bP$qr\x1b\\"), "\x1bP1$r1;24r\x1b\\");
    parser.advance(b"\x1b[3;20r");
    assert_eq!(reply_to(&mut parser, b"\x1bP$qr\x1b\\"), "\x1bP1$r3;20r\x1b\\");
    assert_eq!(reply_to(&mut parser, b"\x1bP$qrr\x1b\\"), "\x1bP0$r\x1b\\");
}

/// The primary device attributes name Sixel, which image tools look for before they send it.
#[test]
fn device_attributes_name_sixel() {
    assert_eq!(reply_to(&mut parser(8, 2), b"\x1b[c\x1b[0c\x1b[1c"), "\x1b[?62;4c\x1b[?62;4c");
}

/// `CSI 18 t` reports the text area in cells and `CSI 14 t` in pixels, both height first. The
/// pixel size is the whole cell size times the cells, so dividing gives what `CSI 16 t` reports.
#[test]
fn size_queries_report_the_text_area() {
    let mut parser = parser(80, 24);
    assert_eq!(reply_to(&mut parser, b"\x1b[18t"), "\x1b[8;24;80t");
    assert_eq!(reply_to(&mut parser, b"\x1b[14t"), "", "no cell size yet");
    parser.set_cell_pixel_size(9.6, 20.4);
    assert_eq!(reply_to(&mut parser, b"\x1b[14t\x1b[16t"), "\x1b[4;480;800t\x1b[6;20;10t");
    parser.resize(100, 30);
    assert_eq!(reply_to(&mut parser, b"\x1b[14t\x1b[18t"), "\x1b[4;600;1000t\x1b[8;30;100t");
    assert_eq!(reply_to(&mut parser, b"\x1b[14;2t\x1b[18;1t\x1b[8;10;10t"), "");
}
