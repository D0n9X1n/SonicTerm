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

/// Captures with no owned heap need neither a counter nor a reference to an existing one.
/// Nonempty payloads share one counter per parser, independent of the number of Arc readers.
#[test]
fn facts_charge_is_lazy_and_reuses_the_parser_gauge() {
    let mut parser = terminal();
    let grid = parser.grid_mut().freeze_view(None);
    let empty = parser.display_facts(&grid);
    assert!(parser.facts_bytes.get().is_none());
    assert_eq!(parser.display_facts_amount(), Default::default());
    parser.advance(b"\x1b]2;abc\x07");
    let grid = parser.grid_mut().freeze_view(None);
    let first = Arc::new(parser.display_facts(&grid));
    let gauge = parser.facts_bytes.get().unwrap();
    let reader = Arc::clone(&first);
    let second = parser.display_facts(&grid);
    assert!(Arc::ptr_eq(gauge, parser.facts_bytes.get().unwrap()));
    assert_eq!(Arc::strong_count(gauge), 3, "parser and two distinct payloads");
    let header = 2 * size_of::<usize>() + size_of::<std::sync::atomic::AtomicUsize>();
    let amount = |bytes: usize| sonicterm_types::ResourceAmount { bytes: header + bytes, items: 0 };
    assert_eq!(parser.display_facts_amount(), amount(6));
    drop((first, second));
    assert_eq!(parser.display_facts_amount(), amount(3));
    drop(reader);
    assert_eq!(parser.display_facts_amount(), amount(0));
    parser.advance(b"\x1b]2;\x07");
    let grid = parser.grid_mut().freeze_view(None);
    let cleared = parser.display_facts(&grid);
    assert_eq!(cleared.title(), Some(""));
    assert_eq!(empty.title(), None);
    assert_eq!(Arc::strong_count(parser.facts_bytes.get().unwrap()), 1);
}

/// The gauge must outlive parser destruction without retaining the parser or its publications.
/// Release distinct payloads on two threads, then check the remaining charge and final teardown.
#[test]
fn facts_charge_concurrent_release_outlives_parser() {
    use std::sync::{atomic::Ordering, Barrier};
    let mut parser = terminal();
    parser.advance(b"\x1b]2;held\x07");
    let grid = parser.grid_mut().freeze_view(None);
    let held = parser.display_facts(&grid);
    let local = parser.display_facts(&grid);
    let remote = parser.display_facts(&grid);
    let gauge = Arc::downgrade(parser.facts_bytes.get().unwrap());
    drop(parser);
    assert_eq!(gauge.upgrade().unwrap().load(Ordering::Relaxed), 12);
    let start = Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            drop(remote);
        });
        start.wait();
        drop(local);
    });
    assert_eq!(gauge.upgrade().unwrap().load(Ordering::Relaxed), 4);
    assert_eq!(held.title(), Some("held"));
    drop(held);
    assert!(gauge.upgrade().is_none());
}

// Price each distinct string allocation as the registry does: two Arc counts and padded UTF-8.
fn link_string_bytes(text: &str) -> usize {
    (2 * size_of::<usize>() + text.len()).next_multiple_of(8)
}

fn frozen_link_bytes(parser: &Parser) -> usize {
    let amount = parser.display_facts_amount();
    assert_eq!(amount.items, 0);
    amount.bytes
}

const SHARED_LINKS: &[u8] = b"\x1b]8;id=alpha;https://shared.invalid/xy\x07abc\
    \x1b]8;id=beta;https://shared.invalid/xy\x07def\x1b]8;;\x07";

/// An identical live parser cancels table and tracking costs at every release. Only the
/// displaced strings differ, even when a worker keeps an alias of the last remaining payload.
#[test]
fn frozen_links_shared_strings_follow_the_final_reader_after_gc_and_reset() {
    let strings = link_string_bytes("https://shared.invalid/xy")
        + link_string_bytes("alpha")
        + link_string_bytes("beta");
    for reset in [false, true] {
        for count in [1, 2, 4] {
            for oldest_first in [false, true] {
                let capture = || {
                    let mut parser = terminal();
                    parser.advance(SHARED_LINKS);
                    let view = parser.grid_mut().freeze_view(None);
                    let first = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
                    let other = view.row_at_abs(0).unwrap()[3].hyperlink().unwrap();
                    assert_ne!(first, other);
                    let mut held = Vec::new();
                    for _ in 0..count {
                        let facts = Arc::new(parser.display_facts(&view));
                        let link = facts.hyperlink(first).unwrap();
                        assert!(Arc::ptr_eq(&link.uri, &facts.hyperlink(other).unwrap().uri));
                        held.push(facts);
                    }
                    if oldest_first {
                        held.reverse();
                    }
                    (parser, held, first)
                };
                let (mut parser, mut held, first) = capture();
                let (live, mut controls, _) = capture();
                assert_eq!(frozen_link_bytes(&parser), frozen_link_bytes(&live));
                if reset {
                    parser.advance(b"\x1bc");
                } else {
                    parser.grid_mut().erase_screen();
                    assert_eq!(parser.performer.reclaim_hyperlinks(), 2);
                }
                assert!(parser.hyperlinks().is_empty());
                assert_eq!(parser.hyperlinks().retained_bytes(), 0);
                let reader = Arc::clone(&held[0]);
                let control = Arc::clone(&controls[0]);
                for remaining in (0..=count).rev() {
                    assert_eq!(
                        frozen_link_bytes(&parser),
                        frozen_link_bytes(&live) + strings,
                        "reset={reset}, count={count}, oldest_first={oldest_first}, remaining={remaining}"
                    );
                    if remaining > 0 {
                        drop(held.pop().unwrap());
                        drop(controls.pop().unwrap());
                    }
                }
                let link = reader.hyperlink(first).unwrap();
                assert_eq!(link.id.as_deref(), Some("alpha"));
                assert_eq!(link.uri.as_ref(), "https://shared.invalid/xy");
                // Even a weak string handle would keep the allocation alive after the last reader.
                assert_eq!(Arc::weak_count(&link.uri), 0);
                assert_eq!(Arc::weak_count(link.id.as_ref().unwrap()), 0);
                std::thread::spawn(move || drop(reader)).join().unwrap();
                drop(control);
                assert_eq!(frozen_link_bytes(&parser), frozen_link_bytes(&live));
            }
        }
    }
}

/// Nonoverlapping client sets still share the URI. Whichever table retires first refunds
/// only its own client, even if the other payload has no entry for that client.
#[test]
fn frozen_links_distinct_clients_release_independently_in_either_order() {
    let capture = || {
        let mut parser = terminal();
        parser.advance(b"\x1b]8;id=alpha;https://shared.invalid/xy\x07x\x1b]8;;\x07");
        let view = parser.grid_mut().freeze_view(None);
        let first = parser.display_facts(&view);
        let alpha = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
        parser.advance(b"\r\x1b]8;id=longer-beta;https://shared.invalid/xy\x07x\x1b]8;;\x07");
        let view = parser.grid_mut().freeze_view(None);
        let second = parser.display_facts(&view);
        let beta = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
        assert!(first.hyperlink(beta).is_none() && second.hyperlink(alpha).is_none());
        assert!(Arc::ptr_eq(
            &first.hyperlink(alpha).unwrap().uri,
            &second.hyperlink(beta).unwrap().uri
        ));
        (parser, [first, second])
    };
    for survivor in [0, 1] {
        let (mut parser, mut held) = capture();
        let (live, mut controls) = capture();
        parser.advance(b"\x1bc");
        let shared = link_string_bytes("https://shared.invalid/xy");
        let clients = ["alpha", "longer-beta"].map(link_string_bytes);
        assert_eq!(
            frozen_link_bytes(&parser),
            frozen_link_bytes(&live) + shared + clients.iter().sum::<usize>()
        );
        held.swap(0, survivor);
        controls.swap(0, survivor);
        let [reader, retired] = held;
        let [control, removed] = controls;
        drop((retired, removed));
        assert_eq!(
            frozen_link_bytes(&parser),
            frozen_link_bytes(&live) + shared + clients[survivor]
        );
        drop((reader, control));
        assert_eq!(frozen_link_bytes(&parser), frozen_link_bytes(&live));
    }
}

/// A surviving anonymous or named open span owns the URI without a cell or a frozen entry.
/// Reclaiming it later transfers the URI, but not the unseen survivor's client id.
#[test]
fn frozen_links_partial_gc_splits_client_and_uri_ownership() {
    for survivor in ["", "id=surviving-client"] {
        let mut parser = terminal();
        parser.advance(b"\x1b]8;id=shown;https://shared.invalid\x07abc\x1b]8;;\x07");
        let view = parser.grid_mut().freeze_view(None);
        let shown = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
        let facts = parser.display_facts(&view);
        let before = frozen_link_bytes(&parser);
        parser.grid_mut().erase_screen();
        parser.advance(format!("\x1b]8;{survivor};https://shared.invalid\x07").as_bytes());
        let open = parser.current_hyperlink().unwrap();
        assert!(facts.hyperlink(open).is_none());
        assert_eq!(parser.performer.reclaim_hyperlinks(), 1);
        assert!(parser.hyperlinks().lookup(shown).is_none());
        let link = facts.hyperlink(shown).unwrap();
        assert!(Arc::ptr_eq(&link.uri, &parser.hyperlinks().lookup(open).unwrap().uri));
        let partial = before + link_string_bytes("shown");
        assert_eq!(frozen_link_bytes(&parser), partial);
        parser.advance(b"\x1b]8;;\x07");
        assert_eq!(parser.performer.reclaim_hyperlinks(), 1);
        assert_eq!(frozen_link_bytes(&parser), partial + link_string_bytes(&link.uri));
    }
}

/// Reinterning the same client text while its URI survives creates only a new client
/// allocation. After RIS both allocations are fresh, and neither absorbs the held generation.
#[test]
fn frozen_links_equal_text_does_not_merge_allocation_generations() {
    let mut parser = terminal();
    parser.advance(SHARED_LINKS);
    let view = parser.grid_mut().freeze_view(None);
    let first = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    let held = parser.display_facts(&view);
    let old = held.hyperlink(first).unwrap();
    let before = frozen_link_bytes(&parser);
    parser.grid_mut().erase_cells(0, 0, 3);
    assert_eq!(parser.performer.reclaim_hyperlinks(), 1);
    parser.advance(b"\x1b]8;id=alpha;https://shared.invalid/xy\x07");
    let current = parser.hyperlinks().lookup(parser.current_hyperlink().unwrap()).unwrap();
    assert_eq!(current, old);
    assert!(Arc::ptr_eq(&old.uri, &current.uri));
    assert!(!Arc::ptr_eq(old.id.as_ref().unwrap(), current.id.as_ref().unwrap()));
    assert_eq!(frozen_link_bytes(&parser), before + link_string_bytes("alpha"));

    let strings =
        link_string_bytes(&old.uri) + link_string_bytes("alpha") + link_string_bytes("beta");
    parser.advance(b"\x1bc");
    parser.advance(SHARED_LINKS);
    let next = parser.grid_mut().freeze_view(None);
    let second = next.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    let current = parser.hyperlinks().lookup(second).unwrap();
    assert_eq!(current, old);
    assert!(!Arc::ptr_eq(&old.uri, &current.uri));
    assert!(!Arc::ptr_eq(old.id.as_ref().unwrap(), current.id.as_ref().unwrap()));
    assert_eq!(frozen_link_bytes(&parser), before + strings);
    let fresh = parser.display_facts(&next);
    assert!(Arc::ptr_eq(&fresh.hyperlink(second).unwrap().uri, &current.uri));
    let both = frozen_link_bytes(&parser);
    parser.advance(b"\x1bc");
    assert_eq!(frozen_link_bytes(&parser), both + strings);
    assert_eq!(held.hyperlink(first), fresh.hyperlink(second));
}

/// Repeated captures between samples must not accumulate owners. Empty captures cannot
/// resurrect a retired link, and a held reader must survive the intervening resets.
#[test]
fn frozen_links_unsampled_replacements_release_all_but_the_held_payload() {
    let mut parser = terminal();
    parser.advance(SHARED_LINKS);
    let view = parser.grid_mut().freeze_view(None);
    let shown = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    let held = parser.display_facts(&view);
    parser.advance(b"\x1bc");
    let replace = |parser: &mut Parser| {
        parser.advance(SHARED_LINKS);
        let view = parser.grid_mut().freeze_view(None);
        let current = view.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
        let replacement = parser.display_facts(&view);
        let link = replacement.hyperlink(current).unwrap();
        assert_eq!(Arc::weak_count(&link.uri), 0);
        assert_eq!(Arc::weak_count(link.id.as_ref().unwrap()), 0);
        drop(replacement);
        parser.advance(b"\x1bc");
        let empty = parser.grid_mut().freeze_view(None);
        assert!(parser.display_facts(&empty).hyperlink(current).is_none());
    };
    // Match the peak of two simultaneous tables before comparing retained storage.
    replace(&mut parser);
    let single = frozen_link_bytes(&parser);
    for _ in 0..128 {
        replace(&mut parser);
    }
    assert_eq!(held.hyperlink(shown).unwrap().id.as_deref(), Some("alpha"));
    assert_eq!(frozen_link_bytes(&parser), single);
    drop(held);
    let header = 2 * size_of::<usize>() + size_of::<std::sync::atomic::AtomicUsize>();
    assert_eq!(frozen_link_bytes(&parser), header);
}

/// Each URI gets its own allocation of the same client text. A large displaced set must
/// still deduplicate across payloads without truncating the tail or merging by content.
#[test]
fn frozen_links_large_displaced_set_counts_every_physical_string() {
    let mut parser = terminal();
    parser.resize(80, 2);
    let mut strings = 0;
    for index in 0..65 {
        let uri = format!("https://large.invalid/{index}");
        parser.advance(format!("\x1b]8;id=common;{uri}\x07x").as_bytes());
        strings += link_string_bytes(&uri) + link_string_bytes("common");
    }
    assert_eq!(parser.hyperlinks().len(), 65);
    let view = parser.grid_mut().freeze_view(None);
    let first = parser.display_facts(&view);
    let second = parser.display_facts(&view);
    let row = view.row_at_abs(0).unwrap();
    let before = frozen_link_bytes(&parser);
    parser.advance(b"\x1bc");
    for (index, cell) in row.iter().take(65).enumerate() {
        let id = cell.hyperlink().unwrap();
        let link = first.hyperlink(id).unwrap();
        assert_eq!(link.id.as_deref(), Some("common"));
        assert_eq!(link.uri.as_ref(), format!("https://large.invalid/{index}"));
        assert!(Arc::ptr_eq(&link.uri, &second.hyperlink(id).unwrap().uri));
    }
    assert_eq!(frozen_link_bytes(&parser), before + strings);
}
