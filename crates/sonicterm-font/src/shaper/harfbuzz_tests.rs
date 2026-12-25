use super::*;
use crate::locator::{FontDataHandle, FontDataSource, FontOrigin};
use std::path::PathBuf;

// A real fallback error keeps stage identity but never persists the affected run or raw shape dumps.
#[test]
fn production_shaping_logs_exclude_payloads_from_crash_history() {
    const CHILD: &str = "SONICTERM_FONT_LOG_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut failures = Vec::new();
        for filter in ["sonicterm=warn", "sonicterm=trace"] {
            let output = crate::lib_tests::child_output(std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "shaper::harfbuzz::harfbuzz_tests::production_shaping_logs_exclude_payloads_from_crash_history", "--nocapture"])
                .env(CHILD, "1")
                .env("RUST_LOG", filter));
            if !output.status.success() {
                failures.push(format!(
                    "{filter}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        return;
    }
    let directory = std::env::temp_dir().join(format!("sonicterm-font-log-{}", std::process::id()));
    let guard =
        sonicterm_logging::init_in(&sonicterm_logging::LoggingConfig::default(), &directory)
            .unwrap();
    let base = ParsedFont::from_locator(&bundled_font_handle()).unwrap();
    let mut absent = base.clone();
    absent.handle.source = FontDataSource::OnDisk(directory.join("missing.ttf"));
    let config = config::ConfigHandle::new(config::Config::default());
    let shaper = HarfbuzzShaper::new(&config, &[base, absent], 2).unwrap();
    let text = "synthetic-run-\u{1f600}\u{fe0e}";
    let mut missing = Vec::new();
    let glyphs = shaper
        .shape(text, 12.0, 96, &mut missing, None, Direction::LeftToRight, None, None)
        .unwrap();
    assert!(!glyphs.is_empty());
    tracing::warn!(target: "sonicterm_font::control", "font-warn-positive-control");
    let dump =
        sonicterm_logging::crash::__test_write_dump(&directory.join("dump"), "synthetic").unwrap();
    let history = std::fs::read_to_string(dump).unwrap();
    drop(guard);
    let mut sink = String::new();
    for entry in std::fs::read_dir(&directory).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().starts_with("sonicterm.log") {
            sink.push_str(&std::fs::read_to_string(entry.path()).unwrap());
        }
    }
    let trace_requested = std::env::var("RUST_LOG").unwrap() == "sonicterm=trace";
    assert_eq!(sink.contains("synthetic-run-"), trace_requested);
    assert_eq!(sink.contains("sonicterm_font::payload"), trace_requested);
    assert!(history.contains("font-warn-positive-control"));
    assert!(history.contains("font fallback shaping failed"), "{history}");
    assert!(!history.contains("synthetic-run-") && !history.contains('\u{1f600}'));
    assert!(!history.contains("info_clusters:") && !history.contains("cluster_resolver:"));
    std::fs::remove_dir_all(directory).unwrap();
}

fn bundled_font_handle() -> FontDataHandle {
    FontDataHandle {
        source: FontDataSource::OnDisk(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("test-fonts/rec-mono/RecMonoSt.Helens-Regular.ttf"),
        ),
        index: 0,
        variation: 0,
        origin: FontOrigin::BuiltIn,
        coverage: None,
    }
}

#[test]
fn missing_fallback_replaces_a_nonzero_multibyte_cluster_without_panicking() {
    // A stale fallback must map its three-byte replacement back to the original source range.
    let base = ParsedFont::from_locator(&bundled_font_handle()).unwrap();
    let mut missing_fallback = base.clone();
    missing_fallback.handle.source = FontDataSource::OnDisk(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/shaper/sonicterm-missing-fallback-font.ttf"),
    );
    let config = config::ConfigHandle::new(config::Config::default());
    let shaper = HarfbuzzShaper::new(&config, &[base, missing_fallback], 2).unwrap();
    let text = "a\u{1f600}\u{fe0e}";
    let mut no_glyphs = Vec::new();

    let glyphs = shaper
        .shape(text, 12.0, 96, &mut no_glyphs, None, Direction::LeftToRight, None, None)
        .unwrap();

    let replacements: Vec<_> = glyphs.iter().filter(|glyph| glyph.cluster == 1).collect();
    assert!(!replacements.is_empty(), "missing fallback should preserve the source cluster");
    assert!(replacements
        .iter()
        .any(|glyph| { matches!(glyph.only_char, Some(std::char::REPLACEMENT_CHARACTER | '?')) }));
    assert_eq!(
        replacements.iter().map(|glyph| u16::from(glyph.num_cells)).sum::<u16>(),
        UnicodeWidthStr::width("\u{1f600}\u{fe0e}") as u16
    );
    // The stale face failed before every font was tried, so nothing is known to be missing.
    assert_eq!(no_glyphs, []);
}

#[test]
fn a_replacement_between_two_ranges_loses_no_missing_character() {
    // Shaping a replacement reports into the same list as the text around it, so each must keep the
    // other's characters: fallback discovery loads fonts only for what the list holds.
    let mut no_glyphs = Vec::new();
    for text in ["a\u{1f600}", "??", "a\u{1f600}", "a\u{1f600}", "\u{1f600}", "??"] {
        record_missing_text(&mut no_glyphs, text);
        assert!(text.chars().all(|character| no_glyphs.contains(&character)), "{text:?}");
    }
    assert_eq!(no_glyphs.iter().collect::<String>(), "a\u{1f600}??a\u{1f600}??");
}

#[test]
fn a_text_with_many_unresolved_ranges_is_reported_missing_once() {
    // Resolved letters split the text into separate unresolved ranges; each reports the whole text.
    let base = ParsedFont::from_locator(&bundled_font_handle()).unwrap();
    let config = config::ConfigHandle::new(config::Config::default());
    let shaper = HarfbuzzShaper::new(&config, &[base], 1).unwrap();
    let mut no_glyphs = vec!['z'];
    let mut shape = |text: &str| {
        shaper
            .shape(text, 12.0, 96, &mut no_glyphs, None, Direction::LeftToRight, None, None)
            .unwrap();
        no_glyphs.iter().collect::<String>()
    };

    // An earlier text stays recorded, and a different one is still added.
    assert_eq!(shape("a\u{1f600}b\u{1f601}c\u{1f602}"), "za\u{1f600}b\u{1f601}c\u{1f602}");
    assert_eq!(shape("\u{1f603}"), "za\u{1f600}b\u{1f601}c\u{1f602}\u{1f603}");
}

/// The on-disk face at `path`, face 0.
fn face_at(path: PathBuf) -> FontDataHandle {
    FontDataHandle { source: FontDataSource::OnDisk(path), ..bundled_font_handle() }
}

/// Exercise the actual loader: warm slots do not open, errors still count, and an unused
/// discovered face unloads and reopens without changing glyph placement or missing clusters.
#[test]
fn body_shape_cold_attempts_count_reopens_and_failures_not_warm_slots() {
    use super::super::body_diagnostics::{candidate_counts, operation_counts, BodyShapeAttempt};
    let italic = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-fonts/rec-mono/RecMonoSt.Helens-Italic.ttf");
    let handles = [bundled_font_handle(), face_at(italic)];
    let shaper = shaper_with(&handles, 1);
    let mut absent = shaper_with(&handles, 2);
    absent.handles[0].handle.source = FontDataSource::OnDisk("missing-face.ttf".into());
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("render_timing=debug")
        .with_writer(std::io::sink)
        .finish();
    let shape = |shaper: &HarfbuzzShaper, text: &str| shape_at(shaper, text, 12., 96);
    let control = shaper_with(&handles, 1);
    let samples = ["a😀", "一\u{35c}", "E\u{302}", "👩\u{200d}💻", "😀\u{fe0e}"];
    let expected = samples.map(|text| shape(&control, text));
    sonicterm_logging::test_capture::with_default(subscriber, || {
        let _attempt = BodyShapeAttempt::enter_uncached();
        assert_eq!(shape(&shaper, samples[0]), expected[0]);
        assert_eq!(shape(&shaper, samples[0]), expected[0]);
        assert_eq!(candidate_counts(), (2, 1, 0, 0, 2));
        assert!(shaper.load_fallback(0, 96, None).unwrap().is_some());
        assert!(shaper.load_fallback(2, 96, None).unwrap().is_none());
        assert_eq!(operation_counts().1, 3);
        assert!(absent.load_fallback(0, 96, None).is_err());
        assert!(absent.load_fallback(0, 96, None).is_err());
        assert_eq!(candidate_counts(), (3, 2, 0, 2, 2));
        for (text, oracle) in samples.into_iter().zip(expected) {
            assert_eq!(shape(&shaper, text), oracle);
        }
    });
}

fn discovered_shaper() -> HarfbuzzShaper {
    let italic = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-fonts/rec-mono/RecMonoSt.Helens-Italic.ttf");
    shaper_with(&[bundled_font_handle(), face_at(italic)], 1)
}

fn shape_at(
    shaper: &HarfbuzzShaper,
    text: &str,
    size: f64,
    dpi: u32,
) -> (Vec<GlyphInfo>, Vec<char>) {
    let mut missing = Vec::new();
    let glyphs = shaper
        .shape(text, size, dpi, &mut missing, None, Direction::LeftToRight, None, None)
        .unwrap();
    (glyphs, missing)
}

/// The same real fallback must still shape each run, but open once per attempt even without logging.
#[test]
fn attempt_reuses_only_the_open_face_not_its_glyphs_or_missing_clusters() {
    use super::super::body_diagnostics::{candidate_counts, operation_counts, BodyShapeAttempt};
    let samples = ["a😀", "b😀", "一\u{35c}", "E\u{302}", "👩\u{200d}💻", "😀\u{fe0e}"];
    let control = discovered_shaper();
    let expected = samples.map(|text| shape_at(&control, text, 12., 96));
    assert!(!expected[0].1.is_empty());
    for timing in [false, true] {
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(if timing { "render_timing=debug" } else { "off" })
            .with_writer(std::io::sink)
            .finish();
        let shaper = discovered_shaper();
        sonicterm_logging::test_capture::with_default(subscriber, || {
            FACES_OPENED.set(0);
            for (expected_opens, cold_opens) in [(2, 2), (3, 1)] {
                let attempt = BodyShapeAttempt::enter(1, 1, false);
                for (text, oracle) in samples.iter().zip(&expected) {
                    assert_eq!(&shape_at(&shaper, text, 12., 96), oracle);
                }
                assert_eq!(FACES_OPENED.get(), expected_opens, "timing={timing}");
                if timing {
                    assert_eq!(candidate_counts(), (cold_opens, 0, 0, 0, 0));
                    assert!(operation_counts().0 > samples.len() as u64);
                }
                drop(attempt);
                assert!(shaper.fonts[1].borrow().is_none());
            }
        });
    }
}

/// A failed discovered open is retried and neither claims nor displaces a deferred slot.
#[test]
fn failed_discovered_opens_leave_the_deferred_slot_available_and_intact() {
    use super::super::body_diagnostics::{candidate_counts, operation_counts, BodyShapeAttempt};
    let mut absent = discovered_shaper();
    absent.handles[1].handle.source = FontDataSource::OnDisk(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-fonts/missing-face.ttf"),
    );
    let other = discovered_shaper();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("render_timing=debug")
        .with_writer(std::io::sink)
        .finish();
    sonicterm_logging::test_capture::with_default(subscriber, || {
        let attempt = BodyShapeAttempt::enter(1, 1, false);
        for failures in 1..=2 {
            assert!(absent.load_fallback(1, 96, Some(12.)).is_err());
            assert!(absent.fonts[1].borrow().is_none());
            assert_eq!(operation_counts(), (0, failures));
            assert_eq!(candidate_counts(), (1, failures - 1, 0, failures, 0));
        }
        // Neither bundled face covers this emoji, so the second shaper can defer its unused face.
        glyphs(&other, "a😀");
        assert!(other.fonts[1].borrow().is_some());
        assert!(absent.load_fallback(1, 96, Some(12.)).is_err());
        assert!(absent.fonts[1].borrow().is_none());
        assert!(other.fonts[1].borrow().is_some());
        glyphs(&other, "b😀");
        assert_eq!(operation_counts().1, 5, "three failures and two successful opens");
        assert_eq!(candidate_counts(), (3, 2, 0, 3, 0));
        drop(attempt);
        assert!(other.fonts[1].borrow().is_none());
    });
}

/// A metrics lookup must open its own pair, even if its size matches the last shape.
#[test]
fn deferred_face_is_evicted_before_metrics_and_incompatible_shapes() {
    use super::super::body_diagnostics::{candidate_counts, BodyShapeAttempt};
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("render_timing=debug")
        .with_writer(std::io::sink)
        .finish();
    sonicterm_logging::test_capture::with_default(subscriber, || {
        let mut shaper = discovered_shaper();
        shaper.handles[1].freetype_load_target = Some(config::FreeTypeLoadTarget::Normal);
        let attempt = BodyShapeAttempt::enter(1, 1, false);
        for (size, dpi, unloaded) in [(12., 96, 0), (13., 96, 1), (13., 144, 2)] {
            shape_at(&shaper, "a😀", size, dpi);
            assert_eq!(candidate_counts().4, unloaded);
        }
        // Change the effective load flags at constant DPI without changing global process state.
        shaper.handles[1].freetype_load_target = Some(config::FreeTypeLoadTarget::Light);
        shape_at(&shaper, "a😀", 13., 144);
        assert_eq!(candidate_counts().4, 3);
        // The effective point size also depends on the fallback face's scale.
        shaper.handles[1].scale = Some(1.25);
        shape_at(&shaper, "a😀", 13., 144);
        assert_eq!(candidate_counts().4, 4);
        shaper.metrics_for_idx(1, 13., 144).unwrap();
        assert_eq!(candidate_counts().4, 5);
        drop(attempt);
        assert!(shaper.fonts[1].borrow().is_some(), "metrics owns the replacement");
    });
}

fn bundled_fallback_chain() -> [FontDataHandle; 4] {
    ["Regular", "Italic", "Bold", "BoldItalic"].map(|style| {
        face_at(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("test-fonts/rec-mono/RecMonoSt.Helens-{style}.ttf")),
        )
    })
}

/// Warm only the configured primary. Every missing cluster still traverses both discovered faces
/// in order, with identical glyphs, advances and missing characters to immediate unloading.
#[test]
fn two_discovered_misses_reuse_both_pairs_without_skipping_shapes() {
    use super::super::body_diagnostics::{candidate_counts, operation_counts, BodyShapeAttempt};
    let handles = bundled_fallback_chain();
    let chain = &handles[..3];
    let control = shaper_with(chain, 1);
    let samples = ["a😀", "b😀", "a😀", "b😀"];
    let expected = samples.map(|text| shape_at(&control, text, 12., 96));
    assert!(!expected[0].1.is_empty());
    for diagnostics in [false, true] {
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(if diagnostics { "render_timing=debug" } else { "off" })
            .with_writer(std::io::sink)
            .finish();
        sonicterm_logging::test_capture::with_default(subscriber, || {
            let shaper = shaper_with(chain, 1);
            glyphs(&shaper, "a");
            for _ in 0..2 {
                FACES_OPENED.set(0);
                let attempt = BodyShapeAttempt::enter(1, 1, false);
                for (text, oracle) in samples.iter().zip(&expected) {
                    assert_eq!(&shape_at(&shaper, text, 12., 96), oracle);
                }
                assert_eq!(FACES_OPENED.get(), 2, "one open per distinct discovered face");
                if diagnostics {
                    assert_eq!(operation_counts(), (16, 2));
                    assert_eq!(candidate_counts(), (2, 0, 0, 0, 0));
                }
                drop(attempt);
                assert!(shaper.fonts[1..].iter().all(|slot| slot.borrow().is_none()));
            }
        });
    }
}

/// Recursion finishes the deepest candidates first. Overflow alone reopens, even when a repeat
/// revisits both reservations before the outer miss finishes.
#[test]
fn three_distinct_misses_reopen_only_the_overflow_pair() {
    use super::super::body_diagnostics::{candidate_counts, operation_counts, BodyShapeAttempt};
    let chain = bundled_fallback_chain();
    let oracle = shape_at(&shaper_with(&chain, 1), "a😀", 12., 96);
    let shaper = shaper_with(&chain, 1);
    glyphs(&shaper, "a");
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("render_timing=debug")
        .with_writer(std::io::sink)
        .finish();
    sonicterm_logging::test_capture::with_default(subscriber, || {
        FACES_OPENED.set(0);
        let attempt = BodyShapeAttempt::enter(1, 1, false);
        for _ in 0..4 {
            assert_eq!(shape_at(&shaper, "a😀", 12., 96), oracle);
        }
        assert_eq!(operation_counts(), (20, 6));
        assert_eq!(candidate_counts(), (3, 3, 0, 0, 4));
        assert_eq!(FACES_OPENED.get(), 6);
        assert!(shaper.fonts[1].borrow().is_none());
        for index in [2, 3] {
            assert_eq!(shaper.fonts[index].borrow().as_ref().unwrap().serial, index as u64);
        }
        drop(shaper);
        assert_eq!(candidate_counts().4, 6, "the owning attempt pays for both final unloads");
        drop(attempt);
    });
}

/// A changed variation invalidates just its own pair before the fallible native open. An error
/// must leave the other reservation warm and the vacancy available for a new shaper.
#[test]
fn two_pending_pairs_isolate_incompatible_loads_and_failures() {
    let chain = bundled_fallback_chain();
    let mut shaper = shaper_with(&chain[..3], 1);
    let other = discovered_shaper();
    let attempt = crate::shaper::BodyShapeAttempt::enter(1, 1, false);
    glyphs(&shaper, "a😀");
    let peer = shaper.fonts[1].borrow().as_ref().expect("outer miss is also deferred").serial;
    // A missing source makes the attempted replacement fail on every platform.
    shaper.handles[2].handle.variation = 1;
    shaper.handles[2].handle.source = FontDataSource::OnDisk("missing-variation.ttf".into());
    for _ in 0..2 {
        assert!(shaper.load_fallback(2, 96, Some(12.)).is_err());
        assert!(shaper.fonts[2].borrow().is_none());
    }
    assert_eq!(shaper.fonts[1].borrow().as_ref().unwrap().serial, peer);
    glyphs(&other, "a😀");
    assert!(other.fonts[1].borrow().is_some());
    drop(shaper);
    assert!(other.fonts[1].borrow().is_some());
    drop(attempt);
    assert!(other.fonts[1].borrow().is_none());
}

/// Only two discovered slots can stay warm, even for identical handles in other slots or shapers.
#[test]
fn deferred_face_overflow_unloads_immediately_and_replacement_releases_the_slot() {
    let attempt = crate::shaper::BodyShapeAttempt::enter(1, 1, false);
    let primary = bundled_font_handle();
    let first = shaper_with(&[primary.clone(), primary.clone(), primary.clone(), primary], 1);
    let other = discovered_shaper();
    glyphs(&first, "a😀");
    assert!(first.fonts[1].borrow().is_none());
    assert!(first.fonts[2].borrow().is_some());
    assert!(first.fonts[3].borrow().is_some(), "innermost miss claims the first slot");
    glyphs(&other, "a😀");
    assert!(other.fonts[1].borrow().is_none());
    drop(first);
    glyphs(&other, "a😀");
    assert!(other.fonts[1].borrow().is_some());
    drop(attempt);
    assert!(other.fonts[1].borrow().is_none());
}

/// A later direct cluster promotes the exact pending face without reopening or unloading it.
#[test]
fn productive_discovered_face_survives_attempt_exit() {
    let shaper = discovered_shaper();
    let attempt = crate::shaper::BodyShapeAttempt::enter(1, 1, false);
    glyphs(&shaper, "a😀");
    let opens = FACES_OPENED.get();
    // Start at the discovered Rec Mono face so the configured face cannot claim the letter.
    let shaped = shaper
        .do_shape(1, "a", 12., 96, &mut Vec::new(), None, Direction::LeftToRight, 0..1, None)
        .unwrap();
    assert_eq!(shaped[0].font_idx, 1);
    assert_eq!(FACES_OPENED.get(), opens);
    drop(attempt);
    assert!(shaper.fonts[1].borrow().as_ref().unwrap().shaped_any);
}

/// Promotion vacates exactly one reservation. A repeated miss in the other slot must not
/// duplicate its reservation in the hole or displace a later shaper's candidate.
#[test]
fn two_pending_pairs_promote_one_and_drain_the_rest_on_nested_entry() {
    let shaper = shaper_with(&bundled_fallback_chain()[..3], 1);
    let other = discovered_shaper();
    let outer = crate::shaper::BodyShapeAttempt::enter(1, 1, false);
    glyphs(&shaper, "a😀");
    let opens = FACES_OPENED.get();
    let direct = shaper
        .do_shape(2, "a", 12., 96, &mut Vec::new(), None, Direction::LeftToRight, 0..1, None)
        .unwrap();
    assert_eq!(direct[0].font_idx, 2);
    glyphs(&shaper, "a😀");
    assert_eq!(FACES_OPENED.get(), opens);
    glyphs(&other, "a😀");
    assert!(other.fonts[1].borrow().is_some());
    let inner = crate::shaper::BodyShapeAttempt::enter(2, 1, false);
    assert!(shaper.fonts[1].borrow().is_none());
    assert!(other.fonts[1].borrow().is_none());
    assert!(shaper.fonts[2].borrow().as_ref().unwrap().shaped_any);
    drop(inner);
    drop(outer);
    assert!(shaper.fonts[2].borrow().as_ref().unwrap().shaped_any);
}

/// A nested scope flushes its parent before masking timing; returning an error or unwinding
/// drains the inner slot and restores the parent's ability to defer a new miss.
#[test]
fn deferred_face_is_scoped_across_nested_error_and_unwind() {
    use crate::shaper::BodyShapeAttempt;
    let shaper = discovered_shaper();
    let outer = BodyShapeAttempt::enter(1, 1, false);
    glyphs(&shaper, "a😀");
    assert!(shaper.fonts[1].borrow().is_some());
    let fail = || -> anyhow::Result<()> {
        let _inner = BodyShapeAttempt::enter(2, 1, false);
        assert!(shaper.fonts[1].borrow().is_none());
        glyphs(&shaper, "a😀");
        shaper.metrics_for_idx(9, 12., 96)?;
        Ok(())
    };
    assert!(fail().is_err());
    assert!(shaper.fonts[1].borrow().is_none());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _inner = BodyShapeAttempt::enter(3, 1, false);
        glyphs(&shaper, "a😀");
        panic!("end attempt");
    }));
    assert!(result.is_err());
    assert!(shaper.fonts[1].borrow().is_none());
    glyphs(&shaper, "a😀");
    assert!(shaper.fonts[1].borrow().is_some());
    drop(outer);
    assert!(shaper.fonts[1].borrow().is_none());
}

/// A shaper over `handles` whose first `configured` are the configured chain.
fn shaper_with(handles: &[FontDataHandle], configured: usize) -> HarfbuzzShaper {
    let parsed: Vec<ParsedFont> =
        handles.iter().map(|handle| ParsedFont::from_locator(handle).unwrap()).collect();
    let config = config::ConfigHandle::new(config::Config::default());
    HarfbuzzShaper::new(&config, &parsed, configured).unwrap()
}

/// Each glyph `shaper` gives `text`, as (glyph id, face index).
fn glyphs(shaper: &HarfbuzzShaper, text: &str) -> Vec<(u32, usize)> {
    let mut missing = Vec::new();
    let shaped = shaper
        .shape(text, 12.0, 96, &mut missing, None, Direction::LeftToRight, None, None)
        .unwrap();
    shaped.iter().map(|glyph| (glyph.glyph_pos, glyph.font_idx)).collect()
}

/// Outside a render attempt a configured face stays resident, but an unused discovered face
/// reopens for each missing emoji. Both policies must give the same output across runs.
#[test]
fn configured_faces_stay_resident_and_discovered_faces_unload() {
    let italic = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-fonts/rec-mono/RecMonoSt.Helens-Italic.ttf");
    let opens = |configured: usize| {
        let shaper = shaper_with(&[bundled_font_handle(), face_at(italic.clone())], configured);
        FACES_OPENED.with(|count| count.set(0));
        let first = glyphs(&shaper, "a\u{1f600}");
        for _ in 0..5 {
            assert_eq!(glyphs(&shaper, "a\u{1f600}"), first, "a resident face shapes alike");
        }
        FACES_OPENED.with(std::cell::Cell::get)
    };
    assert_eq!(opens(2), 2, "both configured faces open once");
    assert_eq!(opens(1), 7, "the discovered face reopens for each of the six runs");
}

/// Shaping history never changes a run's glyphs, whether the second face is configured or
/// discovered: 一 after 一 + U+035C with [Symbols Nerd Font Mono, Rec Mono], and E + U+0302 after E
/// and U+0302 alone with [Symbols, CJKSymbolsFallback face 0], whose components map to nothing on
/// their own but whose composition maps. Each matches a fresh shaper.
#[test]
fn shaping_history_never_changes_a_runs_glyphs() {
    let symbols = face_at(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/fonts/SymbolsNerdFontMono-Regular.ttf"),
    );
    let cjk_symbols = PathBuf::from("/System/Library/Fonts/CJKSymbolsFallback.ttc");
    for configured in [1, 2] {
        let handles = [symbols.clone(), bundled_font_handle()];
        let used = shaper_with(&handles, configured);
        glyphs(&used, "\u{4e00}\u{35c}");
        let fresh = glyphs(&shaper_with(&handles, configured), "\u{4e00}");
        assert_eq!(glyphs(&used, "\u{4e00}"), fresh, "一 with {configured} configured");
        if !cjk_symbols.exists() {
            // When: the host has no CJKSymbolsFallback.ttc, the composition case cannot run.
            println!("skipped E + U+0302: {} is absent", cjk_symbols.display());
            continue;
        }
        let handles = [symbols.clone(), face_at(cjk_symbols.clone())];
        let used = shaper_with(&handles, configured);
        glyphs(&used, "E");
        glyphs(&used, "\u{302}");
        let fresh = glyphs(&shaper_with(&handles, configured), "E\u{302}");
        assert_eq!(glyphs(&used, "E\u{302}"), fresh, "E + U+0302 with {configured} configured");
    }
}

/// Full GlyphInfo equality includes glyph and face IDs, clusters, cell widths, advances and
/// offsets. A second pass through the same faces must match a fresh shaper, including missing text.
#[test]
fn body_shape_reuse_preserves_mixed_clusters_and_metrics_across_strikes() {
    use super::super::body_diagnostics::{operation_counts, BodyShapeAttempt};
    let samples = ["a=>b!=c", "E\u{302}", "一\u{35c}", "😀\u{fe0e}", "👩\u{200d}💻", "\u{10ffff}"];
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("render_timing=debug")
        .with_writer(std::io::sink)
        .finish();
    let used = discovered_shaper();
    sonicterm_logging::test_capture::with_default(subscriber, || {
        for dpi in [96, 192, 96] {
            let expected = samples.map(|text| shape_at(&discovered_shaper(), text, 12., dpi));
            for warm in [false, true] {
                let _attempt = BodyShapeAttempt::enter(1, 1, false);
                for (text, oracle) in samples.iter().zip(&expected) {
                    assert_eq!(&shape_at(&used, text, 12., dpi), oracle);
                }
                let (native, opens) = operation_counts();
                assert!(native >= samples.len() as u64);
                println!("dpi={dpi} warm={warm} native={native} opens={opens}");
            }
        }
    });
}

// A fresh face opens once but shapes twice: observe the actual operations, not load_fallback hits.
#[test]
fn body_shape_diagnostic_separates_native_calls_from_cold_opens() {
    use crate::shaper::BodyShapeAttempt;
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("render_timing=debug")
        .with_writer(std::io::sink)
        .finish();
    let shaper = shaper_with(&[bundled_font_handle()], 1);
    sonicterm_logging::test_capture::with_default(subscriber, || {
        let _attempt = BodyShapeAttempt::enter(7, 1, false);
        assert_eq!(glyphs(&shaper, "abc"), glyphs(&shaper, "abc"));
        assert_eq!(super::super::body_diagnostics::operation_counts(), (2, 1));
    });
}
