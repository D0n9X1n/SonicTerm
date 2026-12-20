//! Regression contracts for this responsibility, sharing the existing fixture state.

use super::super::workload_tests::*;
use super::*;

#[test]
fn seeded_rng_matches_reference_splitmix64() {
    // Every fixture derives from this generator; the values come from an independent implementation.
    let mut zero = SeededRng::new(0);
    assert_eq!(
        [zero.next_u64(), zero.next_u64(), zero.next_u64()],
        [0xe220a8397b1dcdaf, 0x6e789e6aa1b965f4, 0x06c45d188009454f]
    );
    let mut other = SeededRng::new(1_234_567);
    assert_eq!(
        [other.next_u64(), other.next_u64(), other.next_u64()],
        [0x599ed017fb08fc85, 0x2c73f08458540fa5, 0x883ebce5a3f27c77]
    );
    let mut bounded = SeededRng::new(7);
    assert!((0..1_000).all(|_| bounded.below(36) < 36));
}

#[test]
fn idle_role_script_is_pinned_line_for_line() {
    // The anchor, session record, acknowledgement and GO handshake are the cleanup contract.
    let idle = plan("S1", "default", false).unwrap();
    assert_eq!(role_script(&idle, SCRATCH, NONCE), IDLE_SCRIPT);
}

#[test]
fn only_the_wide_typing_role_uses_linear_echo() {
    // A narrow editor can fold a long command. Only its typing pane needs raw input, and
    // the prompt must not admit injections if stty failed. Windows keeps its shell.
    for variant in ["wide-8", "wide-16", "wide-32"] {
        for short in [false, true] {
            let posix = plan_for("S13", variant, short, Host::Posix).unwrap();
            let script = role_script(&posix, SCRATCH, NONCE);
            let echo = "stty raw -echo min 1 time 0 && printf 'perf$ ' && exec /bin/cat -u";
            assert!(script.contains(&format!("\n1)\n    {echo}\n    ;;\n")), "{variant}");
            assert_eq!(script.matches("stty").count(), 1);
            assert_eq!(script.matches("exec /bin/zsh -f").count(), posix.roles.len() - 2);
            let windows = plan_for("S13", variant, short, Host::Windows).unwrap();
            assert_eq!(program_steps(windows.roles[1]), [ProgramStep::Shell]);
        }
    }
}

#[test]
fn every_role_script_is_pinned() {
    // A changed script changes what a scenario measures, so every plan's script is pinned.
    let actual: BTreeMap<String, String> = all_plans()
        .iter()
        .map(|plan| (plan_key(plan), sha256_hex(role_script(plan, SCRATCH, NONCE).as_bytes())))
        .collect();
    let mut expected: BTreeMap<String, String> =
        ROLE_SCRIPT_PINS.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
    // Only the short macOS scripts delegate playback. Keep the common pins for every other host.
    if cfg!(target_os = "macos") {
        for (variant, digest) in [
            ("default", "618b80abc5b0bb4b1eadbb3dad64c6925a779e8c8bebb0e644b498a12411ebc7"),
            ("sync", "04b0ee2c3ba8cbcbf3cbd137bb27f3da63264bc54bfed05b1258e5d70700531f"),
        ] {
            *expected.get_mut(&format!("S10 {variant} short")).unwrap() = digest.to_owned();
        }
    }
    assert_eq!(actual, expected, "ROLE_SCRIPT_PINS:\n{}", render_pins(&actual));
}

#[test]
fn every_fixture_is_pinned() {
    // Fixtures are generated, never stored, so their bytes are pinned by hash.
    let actual: BTreeMap<String, String> =
        fixture_sets().iter().map(|(key, files)| (key.clone(), fixture_sha256(files))).collect();
    let expected: BTreeMap<String, String> =
        FIXTURE_PINS.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
    assert_eq!(actual, expected, "FIXTURE_PINS:\n{}", render_pins(&actual));
}

/// A single advance checks the byte budget before cold packing. PTY-sized reads must
/// also trim, and the first eviction must be a byte trim, not a full row FIFO.
#[test]
fn linked_history_chunked_print_reaches_a_real_byte_trim() {
    use sonicterm_grid::grid::{bounded_scrollback_rows, Grid};
    use sonicterm_vt::vt::{CaptureStagingPool, Parser};
    let plan = plan("S1", "status-line", true).unwrap();
    let files = fixtures(&plan);
    let [fixture] = files.as_slice() else { panic!("one linked history") };
    let FixtureBody::Bytes(bytes) = &fixture.body else { panic!("linked history bytes") };
    assert_eq!(bytes.len(), 1_443_893);
    let text = std::str::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 5_000);
    let crlf = text.replace('\n', "\r\n");
    for cols in [250, 237] {
        let rows = plan.window_rows.unwrap();
        let cap = bounded_scrollback_rows(cols, rows, plan.scrollback_rows);
        let mut grid = Grid::new(cols, rows);
        grid.set_scrollback_limit(plan.scrollback_rows);
        let mut parser = Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new());
        let mut first_trim = None;
        for chunk in crlf.as_bytes().chunks(4096) {
            parser.advance(chunk);
            let grid = parser.grid();
            if first_trim.is_none() && grid.budget_trimmed_rows() != 0 {
                assert_eq!(grid.scrollback_evicted(), grid.budget_trimmed_rows());
                first_trim = Some(grid.scrollback_len() as u64 + grid.scrollback_evicted());
            }
        }
        let grid = parser.grid();
        eprintln!("linked history {cols}x{rows}: cap={cap} retained={} evicted={} byte_trim={} first_trim={first_trim:?} bytes={}",
            grid.scrollback_len(), grid.scrollback_evicted(), grid.budget_trimmed_rows(), grid.retained_amount().bytes);
        assert!(
            first_trim.is_some_and(|depth| depth < cap as u64),
            "{cols}: no byte trim before cell cap"
        );
        assert!(grid.budget_trimmed_rows() > grid.budget_trimmed_at_clear());
    }
}

/// Price actual cold rows independently of the live budget's eviction. Reuse the same
/// fixture prefix on flat and packed grids. Short batches of rows plus blank scrolls
/// let each source row go cold without any one grid reaching the byte ceiling.
#[test]
fn linked_history_cold_payload_exceeds_byte_budget_before_cell_cap() {
    use sonicterm_grid::grid::{bounded_scrollback_rows, Grid, MAX_GRID_CELLS};
    use sonicterm_vt::vt::{CaptureStagingPool, Parser};
    let text = String::from_utf8(fixture_bytes(Fixture::LinkedHistory)).unwrap();
    let budget = MAX_GRID_CELLS as usize * std::mem::size_of::<sonicterm_types::Cell>();
    assert_eq!(budget, 24 << 20);
    for cols in [250u16, 237] {
        let rows_per_line = GRID_COLS.div_ceil(usize::from(cols));
        let measured_rows = 2_048 * rows_per_line;
        assert!(measured_rows < bounded_scrollback_rows(cols, 40, 10_000));
        let mut lines = text.lines();
        let mut cold_bytes = 0;
        for _ in 0..4 {
            let mut grid = Grid::new(cols, 1);
            grid.set_scrollback_limit(10_000);
            let mut parser = Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new());
            for _ in 0..512 {
                parser.advance(lines.next().unwrap().as_bytes());
                parser.advance(b"\r\n");
            }
            // The hot suffix is not part of the measured payload.
            for _ in 0..256 {
                parser.advance(b"\r\n");
            }
            let grid = parser.grid();
            assert_eq!(grid.scrollback_evicted(), 0);
            assert_eq!(grid.scrollback_len(), 512 * rows_per_line + 256);
            for row in grid.scrollback_iter().take(512 * rows_per_line) {
                cold_bytes += row.approx_capacity_byte_size() + row.fat_attribute_bytes();
            }
        }
        eprintln!("linked history cols={cols} cold_rows={measured_rows} payload={cold_bytes} budget={budget}");
        assert!(cold_bytes > budget, "{cols}: cold payload {cold_bytes} must exceed {budget}");
    }
}

#[test]
fn fixtures_never_contain_protocol_text() {
    // A fixture holding a sentinel, a READY line or the prompt would end a phase early.
    for (key, files) in fixture_sets() {
        for file in files {
            for needle in [&b"PERF_DONE"[..], b"READY", PROMPT.as_bytes()] {
                assert!(!file.contains(needle), "{key} {} holds {needle:?}", file.relative_path);
            }
        }
    }
}

#[test]
fn bulk_fixture_is_whole_printable_lines_of_the_requested_size() {
    // S3 counts its bytes, so the 50 MiB (5 MiB short) fixture must be exactly that long.
    for (short, mebibytes) in [(false, 50), (true, 5)] {
        let flood = plan("S3", "default", short).unwrap();
        let files = fixtures(&flood);
        let [bulk] = files.as_slice() else { panic!("S3 writes one fixture") };
        assert_eq!(bulk.relative_path, "bulk.txt");
        assert_eq!(bulk.byte_len(), mebibytes << 20);
        let FixtureBody::Repeated { block, count } = &bulk.body else { panic!("bulk repeats") };
        assert_eq!((block.len(), *count), (1 << 20, mebibytes));
        assert_eq!(block.last(), Some(&b'\n'));
        for line in block[..block.len() - 1].split(|byte| *byte == b'\n') {
            assert_eq!(line.len(), 127);
            assert!(line.iter().all(|byte| (0x20..=0x7e).contains(byte)));
        }
    }
}

#[test]
fn frame_fixtures_enter_and_leave_the_alternate_screen() {
    // S10 plays full-screen streams; sync wraps every frame in DEC 2026 brackets and nothing else does.
    for (variant, synchronized) in [("default", false), ("sync", true)] {
        let stream = plan("S10", variant, true).unwrap();
        let frames: Vec<_> = fixtures(&stream)
            .into_iter()
            .map(|fixture| {
                let FixtureBody::Bytes(bytes) = fixture.body else { panic!("frames are bytes") };
                (fixture.relative_path, bytes)
            })
            .collect();
        assert_eq!(frames.len(), 300);
        for (index, (path, bytes)) in frames.iter().enumerate() {
            assert_eq!(*path, format!("frames/{index}"));
            let bracketed = bytes.starts_with(b"\x1b[?2026h") && bytes.ends_with(b"\x1b[?2026l");
            assert_eq!(bracketed, synchronized, "{variant} frame {index}");
            let inner = if synchronized { &bytes[8..bytes.len() - 8] } else { &bytes[..] };
            assert!(!inner.windows(7).any(|window| window == b"\x1b[?2026"), "nested bracket");
        }
        let first = &frames[0].1[if synchronized { 8 } else { 0 }..];
        assert!(first.starts_with(b"\x1b[?1049h\x1b[?7l\x1b[2J"));
        let last = &frames[299].1;
        let last = &last[..last.len() - if synchronized { 8 } else { 0 }];
        assert!(last.ends_with(b"\x1b[?7h\x1b[?1049l"));
    }
}

#[test]
fn sixel_fixture_arrives_as_one_capture() {
    // S11 waits for a registered image, so its fixture must be one complete Sixel DCS.
    use sonicterm_grid::grid::Grid;
    use sonicterm_vt::vt::{CaptureStagingPool, MediaProtocol, Parser, VtEvent};
    let image = plan_for("S11", "default", false, Host::Posix).unwrap();
    let files = fixtures(&image);
    let [sixel] = files.as_slice() else { panic!("S11 writes one fixture") };
    let FixtureBody::Bytes(bytes) = &sixel.body else { panic!("sixel is bytes") };
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(250, 70), None, CaptureStagingPool::new());
    let media: Vec<_> = parser
        .advance(bytes)
        .into_iter()
        .filter_map(|event| match event {
            VtEvent::Media(media) => Some(media),
            _ => None,
        })
        .collect();
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].protocol, MediaProtocol::Sixel);
    assert!(media[0].data.contains(&b'#') && media[0].data.len() > 100);
}

#[test]
fn nonce_avoids_every_fixture_including_repeated_seams() {
    // The sentinel nonce must occur nowhere in a fixture, even across a repeated block's seam.
    let mut rng = SeededRng::new(42);
    let first = format!("{:016x}", rng.next_u64());
    let second = format!("{:016x}", rng.next_u64());
    let clean =
        FixtureFile { relative_path: "clean.txt".into(), body: FixtureBody::Bytes(b"x".to_vec()) };
    assert_eq!(choose_nonce(42, std::slice::from_ref(&clean)), first);
    let body = FixtureBody::Bytes(format!("a{first}b").into_bytes());
    let colliding = FixtureFile { relative_path: "collide.txt".into(), body };
    assert_eq!(choose_nonce(42, &[clean, colliding]), second);
    let (head, tail) = first.split_at(8);
    let block = format!("{tail}----{head}").into_bytes();
    let seam = FixtureFile {
        relative_path: "seam.txt".into(),
        body: FixtureBody::Repeated { block, count: 2 },
    };
    assert!(seam.contains(first.as_bytes()));
    assert_eq!(choose_nonce(42, &[seam]), second);
}

#[test]
fn written_fixtures_match_their_pins() {
    // `write_under` must lay out exactly the bytes the pins hash, including repeated blocks.
    let dir = scratch_dir("fixtures");
    for (scenario, variant, short) in
        [("S9", "default", false), ("S3", "default", true), ("S10", "sync", true)]
    {
        for fixture in fixtures(&plan(scenario, variant, short).unwrap()) {
            fixture.write_under(&dir).unwrap();
            let written = std::fs::read(dir.join(&fixture.relative_path)).unwrap();
            assert_eq!(sha256_hex(&written), fixture_sha256(std::slice::from_ref(&fixture)));
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn image_burst_holds_ten_decodable_pngs_and_its_twin_the_same_text() {
    // S11/burst's comparison against S11/burst-text is valid only if the text is identical and the
    // burst adds exactly ten OSC 1337 images, the first past the 1,024-pixel cap so it resizes.
    const OSC_START: &[u8] = b"\x1b]1337;File=";
    let burst = image_burst(true);
    let text = image_burst(false);
    let osc_count = burst.windows(OSC_START.len()).filter(|window| *window == OSC_START).count();
    assert_eq!(osc_count, BURST_IMAGES);
    let mut stripped = Vec::new();
    let mut rest = burst.as_slice();
    let mut widths = Vec::new();
    while let Some(start) = rest.windows(OSC_START.len()).position(|window| window == OSC_START) {
        stripped.extend_from_slice(&rest[..start]);
        let end = start + rest[start..].iter().position(|byte| *byte == 0x07).unwrap();
        let payload_start = start + rest[start..end].iter().position(|byte| *byte == b':').unwrap();
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD
            .decode(&rest[payload_start + 1..end])
            .unwrap();
        // About 2 MiB each, and the IHDR width, big-endian at bytes 16..20.
        assert!((2_000_000..2_400_000).contains(&png.len()), "{} bytes", png.len());
        widths.push(u32::from_be_bytes(png[16..20].try_into().unwrap()));
        // Skip the BEL and the newline the OSC ends with.
        rest = &rest[end + 2..];
    }
    stripped.extend_from_slice(rest);
    assert_eq!(stripped, text, "the burst's text is its twin's");
    assert_eq!(widths[0], 2_048);
    assert!(widths[1..].iter().all(|width_px| *width_px == 1_024));
    assert_eq!(text.iter().filter(|byte| **byte == b'\n').count(), 1_000);
}

/// Feed the same wheel, search and split-flood fixtures through plain and display
/// captures. Compression may save bytes, never rows, stamps or searchable cells.
#[test]
fn stream_snapshot_keeps_history_and_flood_payloads_bounded() {
    use sonicterm_grid::grid::Grid;
    use sonicterm_vt::vt::{CaptureStagingPool, Parser};

    for (scenario, variant, geometries) in [
        ("S7", "default", [(125, 30), (321, 59)]),
        ("S8", "history", [(90, 20), (102, 20)]),
        ("S2", "flood", [(62, 30), (160, 59)]),
    ] {
        let plan = plan(scenario, variant, true).unwrap();
        let files = fixtures(&plan);
        let [fixture] = files.as_slice() else { panic!("one text fixture") };
        let mut input = Vec::new();
        if let Workload::Flood { lines, .. } = plan.roles[0] {
            input = b"y\r\n".repeat(lines as usize);
        }
        let text = match &fixture.body {
            FixtureBody::Bytes(bytes) => std::str::from_utf8(bytes).unwrap().to_owned(),
            FixtureBody::Repeated { block, count } => {
                std::str::from_utf8(block).unwrap().repeat(*count)
            }
        };
        input.extend_from_slice(text.replace('\n', "\r\n").as_bytes());
        for (cols, rows) in geometries {
            let replay = |display: bool| {
                let mut grid = Grid::new(cols, rows);
                grid.set_scrollback_limit(plan.scrollback_rows);
                let mut parser =
                    Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new());
                let mut pinned = None;
                for chunk in input.chunks(4096) {
                    parser.advance(chunk);
                    let grid = parser.grid_mut();
                    pinned = Some(if display {
                        grid.freeze_display_view(None)
                    } else {
                        grid.freeze_view(None)
                    });
                }
                (parser, pinned.unwrap())
            };
            let (raw, raw_view) = replay(false);
            let (published, published_view) = replay(true);
            let (raw, published) = (raw.grid(), published.grid());
            assert_eq!(raw.scrollback_len(), published.scrollback_len());
            assert_eq!(raw.scrollback_evicted(), published.scrollback_evicted());
            assert_eq!(raw.budget_trimmed_rows(), 0);
            assert_eq!(published.budget_trimmed_rows(), 0);
            assert!(raw.scrollback_iter().eq(published.scrollback_iter()));
            assert!(raw.rows_iter().eq(published.rows_iter()));
            assert!(raw_view.matches_grid(raw) && published_view.matches_grid(published));
            for index in 0..raw.scrollback_len() as u64 + u64::from(rows) {
                assert_eq!(
                    raw.row_content_seq_at_abs(index),
                    published.row_content_seq_at_abs(index)
                );
            }
            let bytes = |grid: &Grid| {
                grid.retained_amount().bytes + grid.view_retention().retained_amount().bytes
            };
            eprintln!(
                "{scenario}/{variant} {cols}x{rows} rows={} raw={} published={}",
                published.scrollback_len(),
                bytes(raw),
                bytes(published)
            );
            assert!(bytes(published) <= bytes(raw));
        }
    }
}
