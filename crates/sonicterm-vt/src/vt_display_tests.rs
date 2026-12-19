use crate::vt::{CaptureStagingPool, Grid, MouseTracking, Parser, SyncState, VtEvent};
use std::sync::Arc;

fn terminal() -> Parser {
    Parser::new_with_staging_pool(Grid::new(16, 2), None, CaptureStagingPool::new())
}

/// Parser mutations and the host consuming its events cannot change an admitted frame's facts.
#[test]
fn frame_keeps_program_metadata_colors_cursor_and_modes() {
    let mut parser = terminal();
    let initial = parser.grid_mut().freeze_view(None);
    assert!(parser.display_facts(&initial).cursor_visible());
    let events = parser.advance(
        b"\x1b]2;window\x07\x1b]1;icon\x07\x1b]7;file://remote/tmp/a%20b\x07\x1b]4;1;#123456\x07\
          \x1b[6 q\x1b[?25l\x1b[?1003;2004h",
    );
    assert!(events.iter().any(|event| matches!(event, VtEvent::CursorVisibility(false))));
    let colors = parser.color_overrides().unwrap().clone();
    let request = parser.cursor_request().unwrap();
    let revision = parser.cwd_revision();
    let view = parser.grid_mut().freeze_view(None);
    let facts = parser.display_facts(&view);
    parser.advance(
        b"\x1b]2;other\x07\x1b]1;new\x07\x1b]7;\x07\x1b]104\x07\x1b[0 q\x1b[?25h\x1b[?1003;2004l",
    );
    assert!(parser.osc7_cwd().is_none());
    assert_ne!(revision, parser.cwd_revision());
    assert_eq!(facts.title(), Some("window"));
    assert_eq!(facts.icon_title(), Some("icon"));
    let cwd = facts.osc7_cwd().unwrap();
    assert_eq!(cwd.authority, "remote");
    assert_eq!(cwd.path, "/tmp/a b");
    assert!(cwd.uri_path);
    assert_eq!(facts.cwd_revision(), revision);
    assert_eq!(facts.cwd(), Some("/tmp/a b"));
    assert_eq!(facts.color_overrides(), Some(&colors));
    assert_eq!(facts.cursor_request(), Some(request));
    assert!(!facts.cursor_visible());
    assert_eq!(facts.mouse_tracking(), MouseTracking::AnyMotion);
    assert!(facts.bracketed_paste_enabled());
    let next = parser.grid_mut().freeze_view(None);
    let current = parser.display_facts(&next);
    assert!(current.cursor_visible());
    assert!(current.color_overrides().is_none());
    assert_eq!(current.mouse_tracking(), MouseTracking::Off);
    assert!(!current.bracketed_paste_enabled());
}

/// A closed OSC 8 span in displayed history keeps its shared strings even after live GC.
#[test]
fn only_displayed_links_survive_parser_reclamation() {
    let mut parser = terminal();
    parser.advance(b"\x1b]8;id=shown;https://shown\x07abc\x1b]8;;\x07\r\nplain\r\n");
    parser.advance(b"\x1b]8;;https://live\x07live\x1b]8;;\x07\x1b]8;;https://open\x07");
    let open = parser.current_hyperlink().unwrap();
    let view = parser.grid_mut().freeze_view(Some(0));
    let shown = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    let live = parser.grid().row_at_abs(2).unwrap()[0].hyperlink().unwrap();
    let facts = parser.display_facts(&view);
    assert!(facts.hyperlink(live).is_none());
    assert!(facts.hyperlink(open).is_none());
    let link = facts.hyperlink(shown).unwrap();
    let source = parser.hyperlinks().lookup(shown).unwrap();
    assert!(Arc::ptr_eq(&link.uri, &source.uri));
    assert!(Arc::ptr_eq(link.id.as_ref().unwrap(), source.id.as_ref().unwrap()));
    parser.advance(b"\x1b]8;;\x07\x1b[3J");
    parser.performer.reclaim_hyperlinks();
    assert!(parser.hyperlinks().lookup(shown).is_none());
    assert_eq!(link.uri.as_ref(), "https://shown");
    assert_eq!(link.id.as_deref(), Some("shown"));
}

/// A frame may cross threads, but must not borrow the parser or observe a later sync reset.
#[test]
fn alternate_screen_sync_facts_are_send_sync_and_preserve_resets() {
    fn shareable<T: Send + Sync + 'static>(_: &T) {}
    let mut parser = terminal();
    parser.advance(b"\x1b[?2026h\x1b[?2026l\x1b[?1049h\x1b[?2026h");
    let view = parser.grid_mut().freeze_view(None);
    assert!(view.is_alt());
    let facts = parser.display_facts(&view);
    shareable(&facts);
    parser.advance(b"\x1b[?1049l\x1bc");
    assert_eq!(parser.synchronized_output().resets, 2);
    drop(parser);
    assert_eq!(facts.synchronized_output(), SyncState { set: true, epoch: 2, resets: 1 });
}

/// A newer donor stamp disables selection reuse, not fresh capture of the receiving grid.
#[test]
fn fresh_display_facts_accept_a_newer_history_stamp() {
    let mut donor = Grid::new(16, 2);
    for _ in 0..32 {
        donor.row_mut(0)[0].ch = 'd';
    }
    let mut parser = terminal();
    parser.advance(b"\x1b]2;receiver\x07");
    *parser.grid_mut().row_mut(0) = donor.row(0).clone();
    parser.grid_mut().scroll_up(1);
    let view = parser.grid_mut().freeze_view(Some(0));
    assert_eq!(view.row_at_abs(0).unwrap()[0].ch, 'd');
    assert!(view.row_content_seq_at_abs(0).unwrap() > view.content_seq());
    assert_eq!(parser.grid().selection_content_key(), None);
    assert_eq!(parser.display_facts(&view).title(), Some("receiver"));
}

/// Equal-sized grids can have matching counters while assigning the same OSC 8 ID to different URIs.
#[test]
#[should_panic(expected = "display view")]
fn rejects_another_parsers_view() {
    let mut other = terminal();
    let view = other.grid_mut().freeze_view(None);
    let _ = terminal().display_facts(&view);
}

/// A grid write between capture and lookup may reclaim or replace links in the visible cells.
#[test]
#[should_panic(expected = "display view")]
fn rejects_a_view_from_before_a_grid_write() {
    let mut parser = terminal();
    let view = parser.grid_mut().freeze_view(None);
    parser.advance(b"later");
    let _ = parser.display_facts(&view);
}

/// Check display text independently of the host-aware path, both before and after a
/// metadata-only replacement. The held facts must also survive destruction of the parser.
fn held_directory(
    parser: &mut Parser,
    display: Option<&str>,
    strict: Option<(&str, &str, bool)>,
    revision: u64,
) -> super::TerminalFacts {
    let expected = strict.map(|(authority, path, uri_path)| crate::vt::Osc7Cwd {
        authority: authority.to_owned(),
        path: path.to_owned(),
        uri_path,
    });
    assert_eq!(parser.cwd(), display);
    assert_eq!(parser.osc7_cwd(), expected.as_ref());
    assert_eq!(parser.cwd_revision(), revision);
    let view = parser.grid_mut().freeze_view(None);
    let held = parser.display_facts(&view);
    assert_eq!(held.cwd(), display);
    assert_eq!(held.osc7_cwd(), expected.as_ref());
    assert_eq!(held.cwd_revision(), revision);

    parser.advance(b"\x1b]7;file://next.invalid/next%20dir\x07");
    let next = parser.grid_mut().freeze_view(None);
    assert_eq!(next.revision(), view.revision());
    let current = parser.display_facts(&next);
    let replacement = crate::vt::Osc7Cwd {
        authority: "next.invalid".into(),
        path: "/next dir".into(),
        uri_path: true,
    };
    assert_eq!(parser.cwd(), Some("/next dir"));
    assert_eq!(parser.osc7_cwd(), Some(&replacement));
    assert_eq!(parser.cwd_revision(), revision + 1);
    assert_eq!(current.cwd(), parser.cwd());
    assert_eq!(current.osc7_cwd(), parser.osc7_cwd());
    assert_eq!(current.cwd_revision(), parser.cwd_revision());
    assert_eq!(held.cwd(), display);
    assert_eq!(held.osc7_cwd(), expected.as_ref());
    assert_eq!(held.cwd_revision(), revision);
    held
}

/// Equal nonempty strings share the frozen path's data, not merely equal text. Bare
/// ConEmu keeps its literal percent and non-URI form; Kitty paths also keep raw percents.
#[test]
fn display_cwd_equal_paths_share_the_frozen_buffer() {
    let long = format!("/{}", "x".repeat(8191));
    let report = format!("7;file://{long}");
    let cases = [
        ("7;file:///local%20dir", "", "/local dir", true),
        ("7;file://remote.invalid/remote%20dir", "remote.invalid", "/remote dir", true),
        ("7;kitty-shell-cwd://host.invalid/raw%20%", "host.invalid", "/raw%20%", true),
        (r#"9;9;"C:\fixture%20dir""#, "", r"C:\fixture%20dir", false),
        ("1337;CurrentDir=file://localhost/c%20d", "localhost", "/c d", true),
        (report.as_str(), "", long.as_str(), true),
    ];
    let shared = cases.map(|(payload, authority, path, uri_path)| {
        let mut parser = terminal();
        parser.advance(format!("\x1b]{payload}\x07").as_bytes());
        let held = held_directory(&mut parser, Some(path), Some((authority, path, uri_path)), 1);
        drop(parser);
        let text = held.cwd().unwrap();
        let strict = held.osc7_cwd().unwrap();
        assert!(!text.is_empty());
        assert_eq!(text, path);
        assert_eq!(strict.path, path);
        text.as_ptr() == strict.path.as_ptr()
    });
    assert_eq!(shared, [true; 6], "local, remote, Kitty, ConEmu, CurrentDir, long");
}

/// The permissive title drops a scheme-less prefix. Bare CurrentDir, malformed input,
/// revocation and explicit clearing must not manufacture authority from display text.
#[test]
fn display_cwd_preserves_independent_paths_and_revocation() {
    held_directory(&mut terminal(), None, None, 0);
    let mut parser = terminal();
    parser.advance(b"\x1b]7;prefix/dir\x07");
    held_directory(&mut parser, Some("/dir"), Some(("", "prefix/dir", true)), 1);
    for (report, display) in [
        (b"1337;CurrentDir=/bare%20dir".as_slice(), Some("/bare%20dir")),
        (b"7;file:///bad%GG", Some("/bad%GG")),
        (b"7;\xff", Some("/keep")),
        (b"7;", None),
    ] {
        let mut parser = terminal();
        parser.advance(b"\x1b]7;file:///keep\x07");
        assert!(parser.osc7_cwd().is_some());
        parser.advance(&[b"\x1b]".as_slice(), report, b"\x07"].concat());
        held_directory(&mut parser, display, None, 2);
    }
}

/// The parser normally fills both fields together. Remove only the display field to
/// prove absence stays distinct from a request to reuse the strict path.
#[test]
fn display_cwd_absent_title_stays_absent_with_a_valid_snapshot() {
    let mut parser = terminal();
    parser.advance(b"\x1b]7;file://remote.invalid/kept\x07");
    assert_eq!(parser.cwd(), Some("/kept"));
    parser.performer.cwd = None;
    held_directory(&mut parser, None, Some(("remote.invalid", "/kept", true)), 1);
}

/// Removing a duplicate path must not increase the inline footprint of every frozen pane.
#[cfg(target_pointer_width = "64")]
#[test]
fn display_cwd_keeps_terminal_facts_within_the_inline_size_limit() {
    let bytes = std::mem::size_of::<super::TerminalFacts>();
    assert!(bytes <= 224, "TerminalFacts occupies {bytes} bytes");
    assert!(std::mem::size_of::<super::DisplayCwd>() <= std::mem::size_of::<Option<String>>());
}
