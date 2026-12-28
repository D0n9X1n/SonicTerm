use super::*;
use crate::vt::vt_performer::ERASE_FILL_BUILDS;
use crate::vt::vt_test_support::*;

fn ascii_parser(cols: u16) -> Parser {
    Parser::new_with_staging_pool(Grid::new(cols, 3), None, CaptureStagingPool::new())
}

/// A linked erase cell owns a rare-attribute box. Only a graphic that can actually wrap needs
/// that materialization; scalar vte dispatch is the independent per-character work control.
#[test]
fn ascii_erase_work_tracks_wraps_not_printed_bytes() {
    let mut counts = Vec::new();
    for scalar in [true, false] {
        let mut parser = ascii_parser(8);
        parser.advance(b"\x1b[31;44;4:3m\x1b]8;;https://example.com\x07\x1b[3;1H");
        assert!(parser.current_hyperlink().is_some());
        for bytes in [b"abcdefgh".as_slice(), b"ijklmnopq", b"rst"] {
            ERASE_FILL_BUILDS.set(0);
            if scalar {
                for &byte in bytes {
                    parser.feed_vte_byte(byte);
                }
            } else {
                parser.advance(bytes);
            }
            counts.push(ERASE_FILL_BUILDS.get());
        }
        assert_eq!(parser.grid().lines_scrolled(), 2);
        let blank = &parser.grid().row(2)[4];
        assert_eq!(blank.bg, Color::Indexed(4));
        assert_eq!(blank.hyperlink(), parser.current_hyperlink());
        assert!(!blank.flags.contains(CellFlags::UNDERLINE));
    }
    eprintln!("erase fills: scalar={:?} runs={:?}", &counts[..3], &counts[3..]);
    assert_eq!(counts, [8, 9, 3, 0, 2, 0]);
}

/// Linked scalar graphics inside the row need no temporary scroll blank. At the
/// margin both a double-width glyph and the three-column Khmer sign can wrap early.
#[test]
fn printable_stream_scalar_fills_preserve_wide_wrap_and_scroll_margins() {
    let mut work = Vec::new();
    for (text, column, wraps) in [("é界λ", 1, false), ("界", 8, true), ("\u{17d8}", 7, true)] {
        let mut parser = ascii_parser(8);
        parser.advance(b"\x1b[2;3r\x1b[44;4m\x1b]8;;https://example.com/\x07");
        parser.advance(format!("\x1b[3;{column}H").as_bytes());
        ERASE_FILL_BUILDS.set(0);
        let (taken, events, replies) = parser.advance_with_replies(text.as_bytes());
        work.push(ERASE_FILL_BUILDS.get());
        assert_eq!(taken, text.len());
        assert!(events.is_empty() && replies.is_empty());
        let row = parser.grid().row(2);
        assert_eq!(row.soft_wrapped_from_previous(), wraps);
        assert_eq!(row[0].ch, text.chars().next().unwrap());
        if wraps {
            assert_eq!(row[7].bg, Color::Indexed(4));
            assert_eq!(row[7].hyperlink(), parser.current_hyperlink());
            assert!(!row[7].flags.contains(CellFlags::UNDERLINE));
        }
    }
    assert_eq!(work, [0, 1, 1]);
}

/// Compare every fragmented prefix and reply against scalar dispatch across changes
/// of style, repeated graphics, invalid UTF-8, synchronization and narrow margins.
#[test]
fn printable_stream_splits_keep_scalar_state_and_replies() {
    for input in [
        "\x1b[?2026h\x1b[31mλ界\u{301}\x1b[6n\x1b[?2026l\x1b[5n".as_bytes(),
        "\x1b]8;;https://example.com/\x07é界\x1b[2b\u{17d8}\x1b]8;;\x07".as_bytes(),
        b"\x1b[32mCompiling\x1b[0m lib v1.0\r\n\xe2bad\tX\x1b[6n",
    ] {
        for cols in [1, 2, 5, 32] {
            for split in 0..=input.len() {
                compare_ascii_chunks(input, split, cols);
            }
        }
    }
}

/// Force only ground graphics through vte. The stream still owns incomplete UTF-8, raw OSC,
/// escapes and reply yields. Compare after each chunk or reply, not only the final screen.
fn compare_ascii_chunks(input: &[u8], split: usize, cols: u16) -> (usize, usize) {
    let mut scalar = ascii_parser(cols);
    let mut runs = ascii_parser(cols);
    let _scalar_hold = scalar.arm_output_tap();
    let _runs_hold = runs.arm_output_tap();
    let mut scalar_work = 0;
    let mut run_work = 0;
    for mut chunk in [&input[..split], &input[split..]] {
        while !chunk.is_empty() {
            ERASE_FILL_BUILDS.set(0);
            let (consumed, events, replies) = runs.advance_with_replies(chunk);
            run_work += ERASE_FILL_BUILDS.get();
            assert!(consumed > 0);
            let mut expected_events = Vec::new();
            let mut expected_replies = Vec::new();
            ERASE_FILL_BUILDS.set(0);
            for (index, &byte) in chunk[..consumed].iter().enumerate() {
                if scalar.escape_family == EscapeFamily::Ground
                    && scalar.performer.fast_path_ready
                    && (0x20..=0x7e).contains(&byte)
                {
                    scalar.feed_vte_byte(byte);
                } else {
                    let (read, emitted, reply) = scalar.advance_with_replies(&[byte]);
                    assert_eq!(read, 1);
                    expected_events.extend(emitted);
                    if !reply.is_empty() {
                        assert_eq!(index + 1, consumed, "reply overtaken at split {split}");
                        expected_replies = reply;
                    }
                }
            }
            scalar_work += ERASE_FILL_BUILDS.get();
            assert_eq!(replies, expected_replies, "split={split}");
            assert_eq!(format!("{events:?}"), format!("{expected_events:?}"), "split={split}");
            assert_eq!(runs.synchronized_output(), scalar.synchronized_output());
            assert_eq!(runs.performer.fast_path_ready, scalar.performer.fast_path_ready);
            assert_eq!(runs.escape_family, scalar.escape_family);
            assert_same_output(&runs, &scalar, &format!("split={split}"));
            assert_same_row_stamps(&runs, &scalar, &format!("split={split}"));
            chunk = &chunk[consumed..];
        }
    }
    (scalar_work, run_work)
}

/// Every split must preserve scalar effects and still avoid needless erase work. Include the
/// delayed-wrap sentinel left after disabling and restoring autowrap, and REP after a run.
#[test]
fn ascii_runs_match_scalar_dispatch_across_every_split() {
    let mut missed = Vec::new();
    for (cols, input) in [
        (5, b"\x1b[2;3r\x1b[3;1H\x1b[44mabcde\x1b[?7l\x1b[?7hF\x1b[6nGHIJK\x1b[2b\rX\tZ\x08!\x07\nend".as_slice()),
        (5, "prefix界\u{301}ab\u{201f}XYZ\r\n\x1b[?7loverwrite\x1b[?7hnext".as_bytes()),
        (4, b"\x1b[2;3r\x1b[3;1H\x1b[1;4:3;38;2;7;8;9;44;58:5:2m\x1b]8;;https://example.com\x07abcdefghijklmn\x1b]8;;\x07\x1b[0mplain"),
        (6, b"\x1b[?2026hInside\x1b[6n\x1b[?2026$pafter\x1b[?2026l\x1b[?2026$p\x1b[5nend"),
        (1, b"\x1b]133;I\x07abc\nXYZ\x1b[?7loverwrite"),
        (4, b"ab\xe2bad\x7fZ\x1b[31\x18after\x1b[?1049halt\x1b[?1049lback"),
    ] {
        for split in 0..=input.len() {
            let (scalar, runs) = compare_ascii_chunks(input, split, cols);
            if runs >= scalar {
                missed.push((cols, split, scalar, runs));
            }
        }
    }
    assert!(
        missed.is_empty(),
        "no work saved at {} splits, first={:?}",
        missed.len(),
        missed.first()
    );
}

/// XY overlaps only the lead or only the continuation of 界. Scalar repair must clear
/// the exposed half whether the parser receives XY together or across a chunk boundary.
#[test]
fn ascii_run_overwriting_wide_cell_matches_scalar_dispatch() {
    for input in ["ab界cd\x1b[2GXY", "ab界cd\x1b[4GXY"] {
        for split in 0..=input.len() {
            compare_ascii_chunks(input.as_bytes(), split, 8);
        }
    }
}

/// An oversized semantic OSC is refused by its own collector, retaining nothing, and swallowed
/// through its terminator, after which output prints again.
#[test]
fn oversized_osc_is_discarded_without_unbounded_buffering() {
    let mut parser = Parser::new(Grid::new(80, 24));
    let mut payload = b"\x1b]8;;https://example.com/".to_vec();
    payload.extend(std::iter::repeat_n(b'a', MAX_ESCAPE_SEQUENCE_BYTES + 1));

    parser.advance(&payload);
    assert!(matches!(parser.raw_osc, Some(RawOsc::Refused { .. })));
    assert_eq!(parser.retained_amount().bytes, 0);

    parser.advance(b"\x1b\\Z");
    assert!(parser.raw_osc.is_none());
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
}

#[test]
fn oversized_csi_resynchronizes_on_final_byte() {
    let mut parser = Parser::new(Grid::new(80, 24));
    let mut payload = b"\x1b[".to_vec();
    payload.extend(std::iter::repeat_n(b'1', MAX_ESCAPE_SEQUENCE_BYTES + 1));

    parser.advance(&payload);
    assert!(parser.discarding_oversized_escape);

    parser.advance(b"mZ");
    assert!(!parser.discarding_oversized_escape);
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
}

#[test]
fn can_and_sub_reset_escape_family_before_oversized_osc() {
    for cancel in [0x18, 0x1a] {
        let mut parser = Parser::new(Grid::new(80, 24));
        parser.advance(&[0x1b, b'[', b'1', cancel]);

        let mut payload = b"\x1b]0;".to_vec();
        payload.extend(std::iter::repeat_n(b'1', MAX_ESCAPE_SEQUENCE_BYTES + 1));
        payload.push(0x07);
        payload.push(b'Z');
        parser.advance(&payload);

        assert!(!parser.discarding_oversized_escape, "cancel byte {cancel:#x}");
        assert_eq!(parser.grid().row(0)[0].ch, 'Z', "cancel byte {cancel:#x}");
    }
}

/// CAN and SUB cancel a Sixel capture without emitting media and return the
/// parser to ground, so the byte after the cancel prints.
#[test]
fn can_and_sub_cancel_sixel_without_emitting_media() {
    // `ESC P ... q` opens a real Sixel capture, so it stages in a private pool.
    let pool = CaptureStagingPool::new();

    for cancel in [0x18, 0x1a] {
        let mut parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, pool.clone());
        let events = parser.advance(&[0x1b, b'P', b'q', b'a', b'b', b'c', cancel, b'Z']);

        assert!(
            events.iter().all(|event| !matches!(event, VtEvent::Media(_))),
            "cancel byte {cancel:#x} emitted media"
        );
        assert_eq!(parser.grid().row(0)[0].ch, 'Z', "cancel byte {cancel:#x}");
    }
}

#[test]
fn overflow_triggering_osc_terminator_is_not_lost() {
    let mut parser = Parser::new(Grid::new(80, 24));
    let mut payload = b"\x1b]8;;".to_vec();
    payload.extend(std::iter::repeat_n(b'a', MAX_ESCAPE_SEQUENCE_BYTES - payload.len()));
    payload.push(0x07);
    payload.push(b'Z');

    parser.advance(&payload);

    assert!(!parser.discarding_oversized_escape);
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
}

#[test]
fn exact_limit_osc_resets_accounting_at_dispatch() {
    let mut parser = Parser::new(Grid::new(80, 24));
    let mut payload = b"\x1b]8;;".to_vec();
    payload.extend(std::iter::repeat_n(b'a', MAX_ESCAPE_SEQUENCE_BYTES - payload.len() - 2));
    payload.extend_from_slice(b"\x1b\\");
    assert_eq!(payload.len(), MAX_ESCAPE_SEQUENCE_BYTES);

    parser.advance(&payload);
    parser.advance(b"Z");

    assert!(!parser.discarding_oversized_escape);
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
}

#[test]
fn consecutive_ground_controls_do_not_consume_escape_budget() {
    let mut parser = Parser::new(Grid::new(80, 24));
    parser.advance(&vec![b'\n'; MAX_ESCAPE_SEQUENCE_BYTES + 1]);
    parser.advance(b"Z");

    assert!(!parser.discarding_oversized_escape);
    assert_eq!(parser.grid().row(parser.grid().rows - 1)[0].ch, 'Z');
}

#[test]
fn st_split_across_escape_limit_is_recognized() {
    let mut parser = Parser::new(Grid::new(80, 24));
    let mut payload = b"\x1b]8;;".to_vec();
    payload.extend(std::iter::repeat_n(b'a', MAX_ESCAPE_SEQUENCE_BYTES - payload.len() - 1));
    payload.push(0x1b);
    assert_eq!(payload.len(), MAX_ESCAPE_SEQUENCE_BYTES);

    parser.advance(&payload);
    parser.advance(b"\\Z");

    assert!(!parser.discarding_oversized_escape);
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
}

/// A Sixel payload longer than the generic escape-sequence limit is staged
/// against the media budget and still surfaces as a Sixel media event.
#[test]
fn large_sixel_uses_media_budget_not_generic_escape_limit() {
    let pool = CaptureStagingPool::new();
    let mut parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, pool.clone());
    let mut payload = b"\x1bPq".to_vec();
    payload.extend(std::iter::repeat_n(b'?', MAX_ESCAPE_SEQUENCE_BYTES + 1));
    payload.extend_from_slice(b"\x1b\\");

    let events = parser.advance(&payload);

    let media = events
        .into_iter()
        .find_map(|event| match event {
            VtEvent::Media(media) => Some(media),
            _ => None,
        })
        .expect("large Sixel DCS should remain a media event");
    assert_eq!(media.protocol, MediaProtocol::Sixel);
    assert!(media.data.len() > MAX_ESCAPE_SEQUENCE_BYTES);
}

/// A completed CSI or OSC is a sequence boundary even when its callback leaves
/// the performer's fast-path mirror false; the following APC must still be owned.
#[test]
fn kitty_apc_dispatches_after_completed_escape_sequences() {
    let pool = CaptureStagingPool::new();
    for prefix in [b"\x1b[0m".as_slice(), b"\x1b]0;title\x07".as_slice(), b"\x1b[2;3HX".as_slice()]
    {
        let mut parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, pool.clone());
        let mut sequence = prefix.to_vec();
        sequence.extend_from_slice(b"\x1b_Gf=100;AAAA\x1b\\");

        let media = only_media(parser.advance(&sequence));

        assert_eq!(media.protocol, MediaProtocol::Kitty);
        assert_eq!(
            KittyCommand::parse(media.metadata.as_bytes()).map(|command| command.format),
            Ok(100)
        );
        assert_eq!(media.data, b"AAAA");
    }

    let mut parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, pool.clone());
    let events = parser.advance(b"\x1b[0m\x1b]0;title\x07\x1b[2;3H\x1b_Gf=100;AAAA\x1b\\");
    assert_eq!(only_media(events).protocol, MediaProtocol::Kitty);
}

/// C1 APC remains recognizable immediately after an ordinary ground control;
/// the control callback must not leave the fast-path mirror stale.
#[test]
fn c1_kitty_apc_dispatches_after_ground_control() {
    let pool = CaptureStagingPool::new();
    let mut parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, pool.clone());

    let media = only_media(parser.advance(b"\n\x9fGf=100;AAAA\x9c"));

    assert_eq!(media.protocol, MediaProtocol::Kitty);
    assert_eq!(media.data, b"AAAA");
}

/// Both APC introducer forms and every PTY chunk boundary must reach the same
/// Kitty capture, including a split between the two bytes of ESC underscore.
#[test]
fn kitty_apc_supports_c1_and_every_buffer_split() {
    let pool = CaptureStagingPool::new();
    for sequence in [b"\x1b_Gf=100;AAAA\x1b\\".as_slice(), b"\x9fGf=100;AAAA\x9c".as_slice()] {
        for split in 0..=sequence.len() {
            let mut parser = Parser::new_with_staging_pool(Grid::new(80, 24), None, pool.clone());
            let mut events = parser.advance(&sequence[..split]);
            events.extend(parser.advance(&sequence[split..]));

            let media = only_media(events);
            assert_eq!(media.protocol, MediaProtocol::Kitty, "split {split}");
            assert_eq!(
                KittyCommand::parse(media.metadata.as_bytes()).map(|command| command.format),
                Ok(100),
                "split {split}"
            );
            assert_eq!(media.data, b"AAAA", "split {split}");
        }
    }
}

/// CAN and SUB abort Kitty staging without leaking an event or exposing the
/// remaining graphics bytes as printable terminal text.
#[test]
fn can_and_sub_cancel_kitty_without_emitting_media() {
    let pool = CaptureStagingPool::new();
    for cancel in [0x18, 0x1a] {
        let mut parser = Parser::new_with_staging_pool(Grid::new(16, 2), None, pool.clone());
        let mut sequence = vec![0x1b, b'_', b'G', b'A', b'A', cancel];
        sequence.extend_from_slice(b"Z");
        let events = parser.advance(&sequence);

        assert!(events.iter().all(|event| !matches!(event, VtEvent::Media(_))));
        assert_eq!(parser.live_capture_count(), 0);
        assert_eq!(parser.grid().row(0)[0].ch, 'Z');
    }
}

/// The parser-owned family mirror follows every vte DCS substate so C1 ST is
/// terminal only after the DCS final byte selects passthrough.
#[test]
fn escape_family_tracks_dcs_substates_and_esc_intermediates() {
    assert_eq!(EscapeFamily::Esc.after_byte(0x20), EscapeFamily::EscIntermediate);
    assert_eq!(EscapeFamily::EscIntermediate.after_byte(b'P'), EscapeFamily::Ground);

    assert_eq!(EscapeFamily::Esc.after_byte(b'P'), EscapeFamily::DcsEntry);
    assert_eq!(EscapeFamily::DcsEntry.after_byte(b'1'), EscapeFamily::DcsParam);
    assert_eq!(EscapeFamily::DcsParam.after_byte(b' '), EscapeFamily::DcsIntermediate);
    assert_eq!(EscapeFamily::DcsIntermediate.after_byte(b'0'), EscapeFamily::DcsIgnore);
    assert_eq!(EscapeFamily::DcsIgnore.after_byte(0x9c), EscapeFamily::DcsIgnore);
    assert_eq!(EscapeFamily::DcsEntry.after_byte(b'q'), EscapeFamily::DcsPassthrough);
    assert_eq!(EscapeFamily::DcsPassthrough.after_byte(0x9c), EscapeFamily::Ground);
}

/// C1 ST terminates only DCS passthrough in vte; before the final byte it must
/// not move the mirror to Ground and let controls bypass vte's DCS state.
#[test]
fn c1_st_before_dcs_hook_keeps_parser_and_vte_in_sync() {
    let mut parser = Parser::new(Grid::new(8, 3));

    parser.advance(b"\x1bP\x9cA\nB");

    assert_eq!(row_text(&parser, 0), "        ");
    assert_eq!(row_text(&parser, 1), "        ");
    parser.advance(b"\x1b\\Z");
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
}

/// Unsupported APC strings remain bounded by media staging and return cleanly
/// to ground without being misclassified as Kitty graphics.
#[test]
fn non_kitty_apc_resynchronizes_without_media() {
    let pool = CaptureStagingPool::new();
    let mut parser = Parser::new_with_staging_pool(Grid::new(16, 2), None, pool.clone());

    let events = parser.advance(b"\x1b_Xnot-kitty\x1b\\Z");

    assert!(events.iter().all(|event| !matches!(event, VtEvent::Media(_))));
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
    assert_eq!(parser.live_capture_count(), 0);
}

/// A non-Kitty APC larger than the generic escape cap still uses bounded media
/// staging, emits no image, and returns to ground after its terminator.
#[test]
fn oversized_non_kitty_apc_is_bounded_and_resynchronizes() {
    let pool = CaptureStagingPool::new();
    let mut parser = Parser::new_with_staging_pool(Grid::new(16, 2), None, pool.clone());
    let mut sequence = b"\x1b_X".to_vec();
    sequence.extend(std::iter::repeat_n(b'A', MAX_MEDIA_PAYLOAD_BYTES + 1));
    sequence.extend_from_slice(b"\x1b\\Z");

    let events = parser.advance(&sequence);

    assert!(events.iter().all(|event| !matches!(event, VtEvent::Media(_))));
    assert_eq!(parser.grid().row(0)[0].ch, 'Z');
    assert_eq!(parser.live_capture_count(), 0);
    assert_eq!(parser.retained_amount().items, 0);
}

/// A non-media C1 control executes in vte ground and must not leave the parser
/// treating the following printable text as an escape continuation.
#[test]
fn ordinary_c1_control_returns_to_printable_ground() {
    let mut parser = Parser::new(Grid::new(8, 1));

    parser.advance(b"\x80ABC");

    assert_eq!(row_text(&parser, 0), "ABC     ");
}

/// C1-looking UTF-8 continuation bytes remain owned by vte while a multibyte
/// code point is split across PTY chunks; they must not start APC or OSC media.
#[test]
fn split_utf8_continuations_are_not_media_introducers() {
    let pool = CaptureStagingPool::new();
    for text in ["\u{075d}", "\u{075f}", "\u{201d}", "\u{201f}", "\u{1f61d}", "\u{1f61f}"] {
        let bytes = text.as_bytes();
        assert!(matches!(bytes[bytes.len() - 1], 0x9d | 0x9f));
        let mut parser = Parser::new_with_staging_pool(Grid::new(8, 1), None, pool.clone());
        let mut events = Vec::new();

        for byte in bytes {
            events.extend(parser.advance(std::slice::from_ref(byte)));
        }

        assert!(events.iter().all(|event| !matches!(event, VtEvent::Media(_))));
        assert_eq!(parser.grid().row(0)[0].ch, text.chars().next().unwrap());
        assert_eq!(parser.live_capture_count(), 0);
    }
}

thread_local! {
    // Bytes the whole-unit paths looked at on this thread, whether or not they took them.
    static EXAMINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Called by each whole-unit path with the bytes it read to decide how much it can take.
pub(super) fn note_examined(count: usize) {
    EXAMINED.set(EXAMINED.get() + count);
}

/// Parsing is linear: however a chunk interrupts the whole-unit paths, each byte is examined a
/// bounded number of times, so a longer chunk costs no more per byte.
#[test]
fn whole_unit_paths_never_rescan_a_chunk() {
    // Ordinary output looks at each byte at most twice: a character that starts a run is examined
    // with it, and a run that ends in one byte left to the parser is not looked at again.
    let ordinary = [
        "aa",
        "a\t",
        "a\r",
        "a\n",
        "a\x7f",
        "a\x07",
        "a界",
        "界",
        "a\u{1f61f}",
        "a\u{301}",
        "\x1b[31mab",
        "\x1b[2;3Hab\n",
        "\x1b]0;t\x07a",
    ];
    // These stop a bounded look-ahead at once: text cut by a C1 control or a malformed byte, and
    // escapes that never become a whole sequence.
    let interrupted: [&[u8]; 8] = [
        "é\u{85}".as_bytes(),
        b"\xc3\xa9\x80",
        b"\xc3\xa9\xff",
        b"\xe2\x94",
        b"\xe2",
        b"\x1b[",
        b"\x1b[11111111111111111111111111111111111111111111111111111111111111\x18",
        b"\x1b[1\x7f",
    ];
    let cases = ordinary
        .iter()
        .map(|unit| (unit.as_bytes(), 2))
        .chain(interrupted.into_iter().map(|unit| (unit, 256)));
    for (unit, most_per_byte) in cases {
        for length in [4096, 65_536] {
            let input = unit.repeat(length / unit.len());
            let mut parser = ascii_parser(80);
            EXAMINED.set(0);
            parser.advance(&input);
            let examined = EXAMINED.get();
            assert!(examined > 0, "{unit:?}: nothing measured");
            assert!(
                examined <= input.len() * most_per_byte,
                "\"{}\" in {} bytes: {examined} examined",
                unit.escape_ascii(),
                input.len()
            );
        }
    }
}

/// Compare styled cells, REP, taps, sync, replies and parser state after every split,
/// including between UTF-8 bytes that look like C1 OSC or APC introducers.
#[test]
fn every_split_matches_scalar_dispatch() {
    for input in [
        "\x1b[31;44;4:3ma\tb\r界\u{301}c\x1b[3b\x7f\u{1f61f}d\x07\n\x1b[0mZ".as_bytes(),
        "\x1b[?2026hA\t\u{201d}B\x1b[6n\rC\x1b[?2026$pD\x1b[?2026l\x1b[5nend".as_bytes(),
        b"\x07\x1b]8;;https://example.com\x07a\tb\x1b[2b\x1b]8;;\x1b\\\n\x07\x1b[6nZ",
        "A\tB\r界\x08CD\t界".as_bytes(),
        b"\xe2\n",
        b"\xe2\x07",
        b"\xe2\x1b[31m",
        b"ab\xe2\tXYZ\n",
        b"A\tB\x1b]0;split title\x1b\\C\rD",
    ] {
        for split in 0..=input.len() {
            compare_ascii_chunks(input, split, 12);
        }
    }
}

/// Yield exactly after DSR. The separately owned suffix is parsed from its own first byte, so no
/// control, second query or reply in it is skipped.
#[test]
fn reply_yields_resume_on_a_fresh_suffix() {
    let mut parser = ascii_parser(40);
    let input = b"ab\tcd\x1b[5nX\rY\x1b[5nZ";
    let (taken, _, reply) = parser.advance_with_replies(input);
    assert_eq!(taken, b"ab\tcd\x1b[5n".len());
    assert_eq!(reply, b"\x1b[0n");
    let suffix = input[taken..].to_vec();
    let (taken, _, reply) = parser.advance_with_replies(&suffix);
    assert_eq!(taken, b"X\rY\x1b[5n".len());
    assert_eq!(reply, b"\x1b[0n");
    assert_eq!(parser.grid().row(0)[0].ch, 'Y');
    let tail = suffix[taken..].to_vec();
    let (taken, _, reply) = parser.advance_with_replies(&tail);
    assert_eq!(taken, 1);
    assert!(reply.is_empty());
    assert_eq!(parser.grid().row(0)[1].ch, 'Z');
}

/// Use the private staging pool in ascii_parser. A media yield can consume zero bytes
/// when the preceding chunk ended at the boundary. Retry the same suffix, never skip it.
#[test]
fn media_yields_keep_the_suffix() {
    for (prefix, protocol) in [
        (b"ab\x9fGa=T,f=100,q=2,c=1,r=1;AAAA\x9c".as_slice(), MediaProtocol::Kitty),
        (b"ab\x1b_Ga=T,f=100,q=2,c=1,r=1;AAAA\x1b\\", MediaProtocol::Kitty),
        (b"ab\x1b]1337;File=inline=1:AAAA\x07", MediaProtocol::Iterm2File),
        (b"ab\x1bPq#1~~\x1b\\", MediaProtocol::Sixel),
    ] {
        let suffix = b"X\tY\rZ";
        let input = [prefix, suffix.as_slice()].concat();
        // Sixel dispatches on DCS unhook at ESC, leaving the ST backslash to vte.
        let boundary = prefix.len() - usize::from(protocol == MediaProtocol::Sixel);
        for split in 0..=prefix.len() {
            let mut parser = ascii_parser(40);
            let mut events = Vec::new();
            let mut yielded = false;
            for (base, chunk) in [(0, &input[..split]), (split, &input[split..])] {
                let mut offset = 0;
                for _ in 0..3 {
                    if offset == chunk.len() {
                        break;
                    }
                    let fresh = chunk[offset..].to_vec();
                    let (taken, emitted, replies) = parser.advance_with_replies(&fresh);
                    assert!(taken <= fresh.len(), "{protocol:?} split {split}");
                    assert!(replies.is_empty());
                    events.extend(emitted);
                    offset += taken;
                    if taken < fresh.len() {
                        assert!(!yielded);
                        yielded = true;
                        assert_eq!(base + offset, boundary, "{protocol:?} split {split}");
                        assert_eq!(row_text(&parser, 0).trim_end(), "ab");
                    }
                }
                assert_eq!(offset, chunk.len(), "{protocol:?} split {split}");
            }
            assert!(yielded, "{protocol:?} split {split}");
            assert_eq!(only_media(events).protocol, protocol);
            assert_eq!(parser.live_capture_count(), 0);
            assert_eq!(parser.escape_family, EscapeFamily::Ground);
            // No host cursor motion is simulated. CR makes the final column independent of image size.
            assert!(row_text(&parser, 0).starts_with("ZbX"));
        }
    }
}

/// Resume after a reply, then alternate shorter and longer buffers with different delimiters:
/// each call parses exactly its own bytes, whatever the call before it held.
#[test]
fn buffers_after_a_reply_are_parsed_on_their_own() {
    let mut parser = ascii_parser(160);
    let mut input = vec![b'a'; 48];
    input.extend_from_slice(b"\x1b[5nX\x07Y");
    let (taken, events, reply) = parser.advance_with_replies(&input);
    assert_eq!(taken, 52);
    assert!(events.is_empty());
    assert_eq!(reply, b"\x1b[0n");
    let shorter = input[taken..].to_vec();
    let mut longer = b"A\n".to_vec();
    longer.extend_from_slice(&[b'b'; 64]);
    for (bytes, bell) in [(&shorter, true), (&longer, false), (&shorter, true)] {
        let (read, events, reply) = parser.advance_with_replies(bytes);
        assert_eq!(read, bytes.len());
        assert!(reply.is_empty());
        if bell {
            assert!(matches!(events.as_slice(), [VtEvent::Bell]));
        } else {
            assert!(events.is_empty());
        }
    }
    assert_eq!(row_text(&parser, 0).trim_end(), format!("{}XYA", "a".repeat(48)));
    assert_eq!(row_text(&parser, 1).trim_end(), format!("{}{}XY", " ".repeat(51), "b".repeat(64)));
}

/// A quiet store must swallow the APC, not print its header or payload, even when a tab
/// broke the preceding ASCII run and the ESC and underscore arrive in different buffers.
#[test]
fn tab_before_kitty_apc_at_every_split() {
    let input = b"A\tB\x1b_Ga=t,f=100,i=7,q=2;AAAA\x1b\\Z";
    for split in 0..=input.len() {
        let mut parser = ascii_parser(40);
        let mut events = Vec::new();
        for chunk in [&input[..split], &input[split..]] {
            events.extend(parser.advance(chunk));
        }
        let media = only_media(events);
        assert_eq!(media.protocol, MediaProtocol::Kitty);
        assert_eq!(media.data, b"AAAA");
        assert_eq!(row_text(&parser, 0).trim_end(), "A       BZ");
        assert_eq!(parser.live_capture_count(), 0);
        assert_eq!(parser.escape_family, EscapeFamily::Ground);
    }
}

/// A C1 APC yields for the host after its ST. The BEL past the yield belongs to the
/// independently allocated suffix and is dispatched once, from there.
#[test]
fn c1_kitty_yield_leaves_the_suffix_for_the_next_call() {
    let mut parser = ascii_parser(40);
    let prefix = b"A\tB\x9fGa=T,f=100,q=2,c=1,r=1;AAAA\x9c";
    let input = [prefix.as_slice(), b"X\x07Y"].concat();
    let (taken, events, reply) = parser.advance_with_replies(&input);
    assert_eq!(taken, prefix.len());
    assert!(reply.is_empty());
    assert_eq!(events.len(), 1);
    let media = only_media(events);
    assert_eq!(media.protocol, MediaProtocol::Kitty);
    assert_eq!(media.data, b"AAAA");
    assert_eq!(row_text(&parser, 0).trim_end(), "A       B");
    let suffix = input[taken..].to_vec();
    let (read, events, reply) = parser.advance_with_replies(&suffix);
    assert_eq!(read, suffix.len());
    assert!(matches!(events.as_slice(), [VtEvent::Bell]));
    assert!(reply.is_empty());
    assert_eq!(row_text(&parser, 0).trim_end(), "A       BXY");
    assert_eq!(parser.live_capture_count(), 0);
}

/// Malformed UTF-8 can consume a control while the whole-unit paths are suspended. Every split
/// must still match scalar dispatch once they resume.
#[test]
fn interrupted_utf8_resumes_like_scalar_dispatch() {
    for prefix in [b"\xe2\n".as_slice(), b"\xe2\x07", b"\xe2\x1b[31m", b"ab\xe2\tXYZ\n", b"\xe2\t"]
    {
        let input = [prefix, b"text\tmore\rinterrupted\x08end-of-region\x07Z"].concat();
        for split in 0..=input.len() {
            compare_ascii_chunks(&input, split, 64);
        }
    }
}

/// A released capture must never print its payload. The leading X and the text after the
/// tab survive, and the distant BEL must be delivered once before the final Z.
fn check_cancelled_suffix(parser: &Parser, events: &[VtEvent]) {
    assert!(matches!(events, [VtEvent::Bell]), "{events:?}");
    assert_eq!(row_text(parser, 0).trim_end(), "AX      after-interruptionZ");
    assert_eq!(parser.live_capture_count(), 0);
    assert_eq!(parser.escape_family, EscapeFamily::Ground);
    assert!(parser.performer.fast_path_ready);
    assert!(!parser.discarding_oversized_escape);
}

/// CAN and SUB release either private capture immediately, and the text after them prints,
/// whether the cancellation shares a buffer with the capture or starts one.
#[test]
fn can_and_sub_resume_ground_after_media() {
    for prefix in [b"A\x9fGa=T,f=100,q=2;AAAA".as_slice(), b"A\x1b_Gf=100;AAAA", b"A\x1bPq#1~~"] {
        for cancel in [0x18, 0x1a] {
            let input = [prefix, &[cancel], b"X\tafter-interruption\x07Z"].concat();
            for split in [0, prefix.len(), prefix.len() + 1] {
                let mut parser = ascii_parser(64);
                let mut events = Vec::new();
                for chunk in [&input[..split], &input[split..]] {
                    events.extend(parser.advance(chunk));
                    if chunk == prefix {
                        assert_eq!(parser.live_capture_count(), 1);
                        assert_eq!(row_text(&parser, 0).trim_end(), "A");
                    }
                }
                check_cancelled_suffix(&parser, &events);
            }
        }
    }
}

/// Host cancellation frees staging but must swallow printable bytes through ST. Split ST
/// across calls, so the backslash that completes it is neither printed nor left behind.
#[test]
fn host_cancel_discards_the_tail_before_fresh_ground() {
    for prefix in [b"A\x1b_Gf=100;AAAA".as_slice(), b"A\x1bPq#1~~"] {
        let mut parser = ascii_parser(64);
        assert!(parser.advance(prefix).is_empty());
        assert_eq!(parser.live_capture_count(), 1);
        assert!(parser.cancel_capture() > 0);
        assert_eq!(parser.live_capture_count(), 0);
        assert!(parser.discarding_oversized_escape);
        for tail in [b"ignored-printable-payload".as_slice(), b"more\x1b"] {
            assert!(parser.advance(tail).is_empty());
            assert_eq!(row_text(&parser, 0).trim_end(), "A");
            assert!(parser.discarding_oversized_escape);
        }
        let fresh = b"\\X\tafter-interruption\x07Z";
        let (taken, events, reply) = parser.advance_with_replies(fresh);
        assert_eq!(taken, fresh.len());
        assert!(reply.is_empty());
        check_cancelled_suffix(&parser, &events);
    }
}

/// Plain rows enter the grid as one span, not one scalar call per byte. The
/// scalar oracle includes the same CR/LF, scroll, tap and generation effects.
#[test]
fn printable_stream_plain_rows_skip_scalar_dispatch() {
    use crate::vt::vt_performer::SCALAR_GRAPHICS;
    let mut line = b"compile output ".repeat(9);
    line.truncate(127);
    line.extend_from_slice(b"\r\n");
    let input = line.repeat(64);
    let mut scalar = ascii_parser(160);
    let mut runs = ascii_parser(160);
    let _scalar_tap = scalar.arm_output_tap();
    let _runs_tap = runs.arm_output_tap();
    SCALAR_GRAPHICS.set(0);
    for &byte in &input {
        scalar.feed_vte_byte(byte);
    }
    let control = SCALAR_GRAPHICS.replace(0);
    let (taken, events, replies) = runs.advance_with_replies(&input);
    let calls = SCALAR_GRAPHICS.get();
    assert_eq!(taken, input.len());
    assert!(events.is_empty() && replies.is_empty());
    assert_eq!(runs.output_tap_since(0), scalar.output_tap_since(0));
    let (actual, expected) = (runs.grid(), scalar.grid());
    assert_eq!(actual.cursor, expected.cursor);
    assert_eq!(actual.content_seq(), expected.content_seq());
    assert_eq!(actual.revision(), expected.revision());
    assert_eq!(actual.dirty_generation(), expected.dirty_generation());
    assert_eq!(actual.lines_scrolled(), expected.lines_scrolled());
    assert!(actual.rows_iter().eq(expected.rows_iter()));
    assert!(actual.scrollback_iter().eq(expected.scrollback_iter()));
    assert_eq!(control, 64 * 127);
    assert_eq!(calls, 0, "scalar dispatches for {control} plain graphics");
}

/// The one-pass text check accepts exactly the leading bytes the standard library does, cut at the
/// first C0 control or DEL, for every start of a character and every kind of byte after it.
#[test]
fn text_length_agrees_with_the_standard_library() {
    let expected = |bytes: &[u8]| {
        let end = bytes.iter().position(|byte| *byte < 0x20 || *byte == 0x7f);
        let span = &bytes[..end.unwrap_or(bytes.len())];
        std::str::from_utf8(span).map_or_else(|error| error.valid_up_to(), str::len)
    };
    let edges =
        [0x00, 0x1f, 0x20, 0x41, 0x7e, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xff];
    for lead in 0..=255u8 {
        for second in 0..=255u8 {
            for third in edges {
                for fourth in edges {
                    let word = [lead, second, third, fourth];
                    assert_eq!(valid_text_len(&word), expected(&word), "{word:x?}");
                    for tail in [&b"ab"[..], "界é".as_bytes()] {
                        let longer = [b"x", &word[..], tail].concat();
                        assert_eq!(valid_text_len(&longer), expected(&longer), "{longer:x?}");
                    }
                }
            }
        }
        assert_eq!(valid_text_len(&[lead]), expected(&[lead]));
    }
}

/// Wide text goes on over row ends in bulk: only a character that has to wrap by itself, because one
/// column is left, needs the scalar writer.
#[test]
fn wide_text_wraps_in_bulk() {
    use crate::vt::vt_performer::SCALAR_GRAPHICS;
    let mut parser = Parser::new(Grid::new(20, 4));
    SCALAR_GRAPHICS.set(0);
    parser.advance("界".repeat(45).as_bytes());
    assert_eq!(SCALAR_GRAPHICS.get(), 0);
    assert_eq!(parser.grid().cursor.col, 10);
    let mut odd = Parser::new(Grid::new(21, 4));
    odd.advance("界".repeat(45).as_bytes());
    assert_eq!(SCALAR_GRAPHICS.get(), 4, "one character for each row it could not end");
}
