//! Preserved hover path-target regression cases.

use super::super::path_target_tests::*;
use super::*;

/// Publish through the pane's local endpoint, not a separately frozen grid and registry.
/// Pinning is an explicit UI write, so even a metadata-only change gets a new publication.
fn published_hover_view(
    app: &mut App,
    pane_id: u64,
    top: Option<u64>,
) -> Arc<crate::app::pane_publication::PublishedView<crate::app::pane_publication::PaneView>> {
    let pane = app.registry.pane_mut(pane_id).unwrap();
    pane.pin_viewport_top(top);
    let published = pane.display_view().expect("visible pane has a committed view");
    assert_eq!(published.key(), pane.display_key());
    Arc::clone(published)
}

/// A history cell retains its ID after RIS. Alternate two real publications in both orders:
/// neither a cached hit nor a cached miss can cross the exact ID's availability transition.
#[test]
fn frozen_hover_rechecks_the_pointed_history_id_in_both_directions() {
    let (mut app, window, pane, mailbox) = counted_hover_app(40, 4);
    let parser = Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
    parser.lock().advance(
        b"\x1b]8;;https://shown.example/\x07https://label.example/\x1b]8;;\x07\r\n\r\n\r\n\r\n",
    );
    let shown = published_hover_view(&mut app, pane, Some(0));
    let hit = app.cell_target_at(window, pane, 0, 1).unwrap();
    assert!(hit.explicit_hyperlink);
    assert_eq!(hit.display, "https://shown.example/");
    let link = shown.payload.grid.row_at_abs(0).unwrap()[1].hyperlink().unwrap();
    assert!(shown.payload.facts.hyperlink(link).is_some());
    parser.lock().advance(b"\x1bc");
    let cleared = published_hover_view(&mut app, pane, Some(0));
    assert!(app.cell_target_at(window, pane, 0, 1).is_none(), "no fallback to label text");
    parser.lock().advance(b"\x1b]8;;https://other.example/\x07other\x1b]8;;\x07");
    let unrelated = published_hover_view(&mut app, pane, Some(0));
    let other = unrelated.payload.grid.row_at_abs(1).unwrap()[0].hyperlink().unwrap();
    assert_ne!(other, link);
    assert!(unrelated.payload.facts.hyperlink(other).is_some());
    for missing in [&cleared, &unrelated] {
        assert_eq!(missing.payload.grid.identity(), shown.payload.grid.identity());
        assert_eq!(
            missing.payload.grid.row_content_seq_at_abs(0),
            shown.payload.grid.row_content_seq_at_abs(0)
        );
        assert_eq!(missing.payload.grid.row_at_abs(0).unwrap()[1].hyperlink(), Some(link));
        assert_eq!(missing.payload.facts.cwd_revision(), shown.payload.facts.cwd_revision());
        assert!(missing.payload.facts.hyperlink(link).is_none());
    }
    // A change to a different ID, outside the miss's one-row read span, must hit the
    // negative memo. Going back to the old publication resolves only its own destination.
    for (view, resolved, cached) in [
        (&shown, true, false),
        (&shown, true, true),
        (&cleared, false, false),
        (&unrelated, false, true),
        (&shown, true, false),
        (&unrelated, false, false),
        (&shown, true, false),
    ] {
        let (target, reads) = frame_rows::read_observer::observe(|| {
            app.hover_target_from_view(window, pane, 0, 1, &view.payload)
        });
        assert_eq!(target.as_ref(), resolved.then_some(&hit), "serial {}", view.serial);
        assert_eq!(reads.is_empty(), cached, "serial {}", view.serial);
        assert!(reads.iter().all(|&(_, inside)| inside));
    }
    assert_eq!(hover_counts(&app), (7, 5, 2));
    // Event hover and click lookup remain live even with a resolved historical cache entry.
    assert_eq!(app.hover_lookup(window, pane, 0, 1), Ok(None));
    assert!(app.cell_target_at(window, pane, 0, 1).is_none());
    assert_eq!(hover_counts(&app), (8, 6, 2));
    assert_eq!(drained_probes(&mailbox), 0);
}

// A live RIS can precede the next installed frame. Feedback follows the pixels, but
// clicks must never borrow the old destination, even while a cached hit is visible.
#[test]
fn projected_history_link_hover_matches_the_registry_on_each_side_of_reset() {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_render_model::SnapshotSource;
    use sonicterm_ui::pane::Rect;

    for child in [false, true] {
        let (mut app, detached, child_pane, mailbox) = counted_hover_app(40, 4);
        let (owner, pane) = if child {
            (detached, child_pane)
        } else {
            let main = app.__test_seed_tab("hover");
            (app.__test_main_window_id().unwrap(), main)
        };
        let outer = Rect::new(0.0, 0.0, 400.0, 80.0);
        assert!(app.__test_set_child_pane_viewport(owner, outer, 10.0, 20.0));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.cursor_pos = (15.0, 10.0);
        let parser = Arc::clone(&window.panes[&pane].parser);
        parser.lock().resize(40, 4);
        app.__test_publish_pane_output(
            owner,
            pane,
            b"\x1b]8;;https://shown.example/\x07https://label.example/\x1b]8;;\x07\r\n\r\n\r\n\r\n",
        );
        let shown = published_hover_view(&mut app, pane, Some(0));
        let link = shown.payload.grid.row_at_abs(0).unwrap()[1].hyperlink().unwrap();
        let target = app.cell_target_at(owner, pane, 0, 1).unwrap();
        assert!(target.explicit_hyperlink);
        assert_eq!(target.display, "https://shown.example/");
        set_fake_now(test_base());
        app.__test_set_dispatch_clock(fake_now);
        let draw = |app: &mut App, resolved: bool, cached: bool| {
            set_fake_now(fake_now() + std::time::Duration::from_secs(1));
            let before = hover_counts(app);
            let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
            let view = &frame.entries[0].view.payload;
            assert_eq!(view.grid.identity(), shown.payload.grid.identity());
            assert_eq!(
                view.grid.row_content_seq_at_abs(0),
                shown.payload.grid.row_content_seq_at_abs(0)
            );
            assert_eq!(view.grid.row_at_abs(0).unwrap()[1].hyperlink(), Some(link));
            assert_eq!(view.facts.hyperlink(link).is_some(), resolved);
            assert!(app.admit_installed_redraw(owner));
            let result = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |app, source| {
                        let window = &app.registry.windows[&owner];
                        assert_eq!(window.hover_link, resolved);
                        assert_eq!(
                            window.hovered_url.as_ref().map(|hit| hit.url.as_str()),
                            resolved.then_some("https://shown.example/")
                        );
                        assert!(window.link_preview.is_none());
                        source.lend(|panes| {
                            assert_eq!(panes[0].id, pane);
                            assert_eq!(
                                panes[0].grid.row_at_abs(0).unwrap()[1].hyperlink(),
                                Some(link)
                            );
                        });
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                    },
                    |_, _| panic!("no receipts"),
                )
                .unwrap();
            assert!(matches!(result, Some(PresentOutcome::Presented)));
            assert_eq!(
                hover_counts(app),
                (before.0 + 1, before.1 + u64::from(!cached), before.2 + u64::from(cached))
            );
        };
        draw(&mut app, true, false);
        draw(&mut app, true, true);
        app.__test_publish_pane_output(owner, pane, b"\x1bc");
        assert!(app.cell_target_at(owner, pane, 0, 1).is_none());
        assert_eq!(app.hover_lookup(owner, pane, 0, 1), Ok(None));
        // The live miss must not hide a destination still shown by the admitted lease.
        draw(&mut app, true, false);
        assert!(app.cell_target_at(owner, pane, 0, 1).is_none());
        assert!(app.registry.pane_mut(pane).unwrap().adopt_display_view());
        draw(&mut app, false, false);
        draw(&mut app, false, true);
        assert!(app.cell_target_at(owner, pane, 0, 1).is_none());
        assert_eq!(drained_probes(&mailbox), 0);
    }
}

/// Metadata alone changes which local path the same printed cells describe. A remote
/// authority is not a trusted working directory, even when the display path looks local.
#[test]
fn frozen_hover_uses_the_publications_osc7_authority_and_revision() {
    let (mut app, window, pane, mailbox) = counted_hover_app(40, 4);
    let parser = Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
    let relative = if cfg!(windows) { r"src\main.rs" } else { "src/main.rs" };
    let drive = if cfg!(windows) { "/C:" } else { "" };
    let cwd =
        |host: &str, directory: &str| format!("\x1b]7;file://{host}{drive}/{directory}\x1b\\");
    parser.lock().advance(format!("{}{relative}", cwd("", "first")).as_bytes());
    let first = published_hover_view(&mut app, pane, None);
    let original = app.cell_target_at(window, pane, 0, 2).unwrap();
    parser.lock().advance(cwd("", "second").as_bytes());
    let second = published_hover_view(&mut app, pane, None);
    let changed = app.cell_target_at(window, pane, 0, 2).unwrap();
    parser.lock().advance(cwd("other.invalid", "second").as_bytes());
    let remote = published_hover_view(&mut app, pane, None);
    assert!(app.cell_target_at(window, pane, 0, 2).is_none());
    assert_eq!(second.payload.facts.cwd(), remote.payload.facts.cwd());
    assert_ne!(second.payload.facts.osc7_cwd(), remote.payload.facts.osc7_cwd());
    for (view, oracle, directory) in [(&first, &original, "first"), (&second, &changed, "second")] {
        assert_eq!(
            view.payload.grid.row_content_seq_at_abs(0),
            remote.payload.grid.row_content_seq_at_abs(0)
        );
        assert_ne!(view.payload.facts.cwd_revision(), remote.payload.facts.cwd_revision());
        let ResolvedCellTarget::Path(key) = &oracle.target else {
            panic!("local path must require a probe")
        };
        assert_eq!(key.cwd.as_ref(), view.payload.facts.osc7_cwd());
        assert_eq!(key.cwd_revision, view.payload.facts.cwd_revision());
        let expected = PathBuf::from(native_path(directory)).join(relative);
        assert!(key.candidates.iter().any(|candidate| candidate.resolved_path == expected));
        for _ in 0..2 {
            let frozen = app.hover_target_from_view(window, pane, 0, 2, &view.payload);
            assert_eq!(frozen.as_ref(), Some(oracle));
        }
    }
    assert!(app.hover_target_from_view(window, pane, 0, 2, &remote.payload).is_none());
    assert_eq!(hover_counts(&app), (5, 3, 2));
    assert_eq!(app.hover_target_from_view(window, pane, 0, 2, &first.payload), Some(original));
    assert_eq!(app.hover_lookup(window, pane, 0, 2), Ok(None));
    assert_eq!(drained_probes(&mailbox), 0, "detection alone cannot request authorization");
}

/// A publication can outlive edits and a new commit. Under live parser and media custody,
/// a cold lookup must still read its own wide label, and a warm lookup must read no rows.
#[cfg(any(windows, unix))]
#[test]
fn frozen_hover_keeps_cloned_link_spans_without_live_resource_access() {
    use std::sync::atomic::Ordering;
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, window, pane, mailbox) = counted_hover_app(6, 5);
    let state = &app.registry.windows[&window].panes[&pane];
    let parser = Arc::clone(&state.parser);
    let media = Arc::clone(&state.inline_images);
    let signal = Arc::clone(&state.change_signal);
    let output = "\r\n\x1b]8;;https://first.example/\x1b\\ab界cdef\x1b]8;;\x1b\\";
    parser.lock().advance(output.as_bytes());
    let held = published_hover_view(&mut app, pane, None);
    let expected = app.cell_target_at(window, pane, 1, 3).unwrap();
    assert_eq!(app.cell_target_at(window, pane, 2, 1).as_ref(), Some(&expected));
    let spans = [hover_span(1, 0, 6), hover_span(2, 0, 2)];
    assert_eq!(expected.hover_cells.as_ref().unwrap().spans(), spans);
    assert_eq!(expected.label.as_ref().unwrap().text, "ab界cdef");
    assert!(expected.label.as_ref().unwrap().complete);
    parser.lock().advance(b"\x1b[2;1H\x1b[2K\x1b]8;;https://second.example/\x07next\x1b]8;;\x07");
    let current = published_hover_view(&mut app, pane, None);
    let latest = app.cell_target_at(window, pane, 1, 3).unwrap();
    assert_eq!(latest.display, "https://second.example/");
    assert!(current.serial > held.serial);
    let locks = Arc::clone(&app.frame_counters.as_ref().unwrap().dispatch);
    let before = locks.locks.load(Ordering::Relaxed);
    let guard = parser.lock();
    assert_eq!(app.cell_target_lookup(window, pane, 1, 3), Err(()));
    assert_eq!(app.hover_lookup(window, pane, 1, 3), Err(()));
    let images = media.lock();
    let (cold, reads) = {
        let _dispatch = app.frame_dispatch_scope();
        frame_rows::read_observer::observe(|| {
            app.hover_target_from_view(window, pane, 1, 3, &held.payload)
        })
    };
    assert_eq!(cold.as_ref(), Some(&expected));
    assert!(
        !reads.is_empty() && reads.iter().all(|&(row, inside)| inside && (1..=2).contains(&row))
    );
    let (warm, reads) = frame_rows::read_observer::observe(|| {
        app.hover_target_from_view(window, pane, 1, 3, &held.payload)
    });
    assert_eq!(warm, cold);
    assert!(reads.is_empty());
    assert_eq!(
        app.hover_target_from_view(window, pane, 2, 1, &held.payload),
        Some(expected.clone())
    );
    assert_eq!(
        app.hover_target_from_view(window, pane, 1, 3, &current.payload),
        Some(latest.clone())
    );
    assert_eq!(app.hover_target_from_view(window, pane, 1, 3, &held.payload), Some(expected));
    assert_eq!(locks.locks.load(Ordering::Relaxed), before);
    drop(images);
    drop(guard);
    signal.reader_released(|_| panic!("frozen lookup armed a live resource retry"));
    assert_eq!(app.hover_lookup(window, pane, 1, 3), Ok(Some(latest.clone())));
    assert_eq!(app.cell_target_at(window, pane, 1, 3), Some(latest));
    assert_eq!(drained_probes(&mailbox), 0);
}

/// A wrapped path in retained history is provable from either displayed fragment, but not
/// through a clipped head, a clipped tail, or a last row whose successor is offscreen.
#[test]
fn frozen_hover_history_edges_and_absolute_path_spans_match_the_live_oracle() {
    let (mut app, window, pane, mailbox) = counted_hover_app(20, 4);
    let path = native_path("tmp/abcdefghijklmnopqrstuvwxyz.txt");
    let output =
        format!("one\r\ntwo\r\nthree\r\n{path}\r\nnext\r\nfive\r\nsix\r\nseven\r\neight\r\nnine");
    let parser = Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
    parser.lock().advance(output.as_bytes());
    let head = absolute_row_starting_with(parser.lock().grid(), &path[..10]);
    assert_eq!(head, 3);
    assert!(head + 2 < parser.lock().grid().scrollback_len() as u64);
    let tail_width = u16::try_from(path.len() - 20).unwrap();
    for (top, row, complete) in
        [(0, 3, false), (1, 2, false), (2, 1, true), (2, 2, true), (4, 0, false)]
    {
        let published = published_hover_view(&mut app, pane, Some(top));
        let view = &published.payload;
        assert_eq!(view.grid.view_top_abs(), top);
        assert!(view.grid.scrollback_len() as u64 > top);
        let (oracle, live_reads) = frame_rows::read_observer::observe(|| {
            app.cell_target_from_parser(window, pane, row, 3, &parser.lock(), Some(top))
        });
        assert_eq!(oracle.is_some(), complete, "top {top}, row {row}");
        let (target, reads) = frame_rows::read_observer::observe(|| {
            app.hover_target_from_view(window, pane, row, 3, view)
        });
        assert_eq!(target, oracle, "top {top}, row {row}");
        assert_eq!(reads, live_reads, "same bounded detector for both sources");
        assert!(!reads.is_empty());
        assert!(reads
            .iter()
            .all(|&(absolute, inside)| inside && (top..top + 4).contains(&absolute)));
        if let Some(target) = target.as_ref() {
            let ResolvedCellTarget::Path(key) = &target.target else {
                panic!("a path requires a probe")
            };
            assert_eq!(key.pointed, AbsoluteCell { row: top + u64::from(row), col: 3 });
            assert_eq!(key.view_top, top);
            assert_eq!(
                key.rows.iter().map(|entry| entry.row).collect::<Vec<_>>(),
                [head, head + 1]
            );
            let candidate =
                key.candidates.iter().find(|candidate| candidate.display() == path).unwrap();
            assert_eq!(
                candidate.spans.as_slice(),
                [
                    AbsoluteCellSpan { row: head, start_col: 0, end_col: 20 },
                    AbsoluteCellSpan { row: head + 1, start_col: 0, end_col: tail_width },
                ]
            );
            let cells = candidate.visible_cells(pane, top, true).unwrap();
            assert_eq!(cells.spans(), [hover_span(1, 0, 20), hover_span(2, 0, tail_width)]);
        }
        let (again, reads) = frame_rows::read_observer::observe(|| {
            app.hover_target_from_view(window, pane, row, 3, view)
        });
        assert_eq!(again, oracle);
        assert!(reads.is_empty(), "cached hits and misses must not read the viewport");
    }
    assert_eq!(hover_counts(&app), (10, 5, 5));
    assert_eq!(drained_probes(&mailbox), 0);
}

/// Unchanged cells on an alternate screen must not inherit a directory reported by the
/// active multiplexer pane. The same relative text on the primary screen is resolvable.
#[test]
fn frozen_hover_rejects_alternate_screen_relative_text() {
    let (mut app, window, pane, mailbox) = counted_hover_app(40, 4);
    let relative = if cfg!(windows) { r"src\main.rs" } else { "src/main.rs" };
    let cwd = if cfg!(windows) { "file:///C:/work" } else { "file:///work" };
    let parser = Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
    parser.lock().advance(format!("\x1b]7;{cwd}\x1b\\{relative}").as_bytes());
    let primary = published_hover_view(&mut app, pane, None);
    let oracle = app.cell_target_at(window, pane, 0, 2).unwrap();
    parser.lock().advance(format!("\x1b[?1049h{relative}").as_bytes());
    let alternate = published_hover_view(&mut app, pane, None);
    assert!(alternate.payload.grid.is_alt());
    assert!(alternate.payload.facts.osc7_cwd().is_some());
    assert!(app.cell_target_at(window, pane, 0, 2).is_none());
    assert_eq!(app.hover_target_from_view(window, pane, 0, 2, &primary.payload), Some(oracle));
    assert!(app.hover_target_from_view(window, pane, 0, 2, &alternate.payload).is_none());
    assert_eq!(drained_probes(&mailbox), 0);
}

/// With the pointer still and the rows detection read unchanged while another row streams, every
/// frame after the first reuses the cached result: zero further detections and zero further probe
/// submissions, counted through the injected mailbox.
#[cfg(unix)]
#[test]
fn a_still_pointer_over_unchanged_rows_detects_once_while_other_rows_stream() {
    let (mut app, window, pane, mailbox) = counted_hover_app(40, 6);
    assert!(app.__test_advance_child_pane_parser(window, pane, b"/tmp/sonicterm-cache/notes.txt"));
    for frame in 0..20 {
        frame_hover(&mut app, window, pane, (0, 3));
        let streamed = format!("\x1b[5;1H{frame:>4} streamed");
        assert!(app.__test_advance_child_pane_parser(window, pane, streamed.as_bytes()));
    }
    assert_eq!(hover_counts(&app), (20, 1, 19));
    assert_eq!(drained_probes(&mailbox), 1, "only the first frame submits a probe");
    assert_eq!(app.frame_counters.as_ref().unwrap().hover.probes_submitted, 1);
}

/// A change to one row detection read causes exactly one detection on the next lookup, and the
/// lookup after it reuses that result.
#[cfg(unix)]
#[test]
fn one_dependency_row_change_detects_once_then_reuses() {
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 6);
    assert!(app.__test_advance_child_pane_parser(window, pane, b"/tmp/sonicterm-cache/notes.txt"));
    frame_hover(&mut app, window, pane, (0, 3));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1));
    assert!(app.__test_advance_child_pane_parser(window, pane, b"\x1b[1;36Hx"));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (3, 2, 1), "the changed row detects again");
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (4, 2, 2), "and the next lookup reuses it");
}

/// Same-cell motion and a modifier change hit the cache, through both the frame path and the
/// event-time lookup, while the apply that follows still flips the underline's `active` state.
#[test]
fn same_cell_motion_and_modifier_changes_hit_the_cache_and_still_apply() {
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
    assert!(app.__test_advance_child_pane_parser(window, pane, b"https://example.com/"));
    let active = |app: &App| app.registry.windows[&window].hovered_url.as_ref().unwrap().active();
    frame_hover(&mut app, window, pane, (0, 3));
    assert!(!active(&app));
    set_open_modifier(&mut app, window, true);
    let lookup = app.hover_lookup(window, pane, 0, 3);
    app.apply_target_lookup(window, lookup);
    assert!(active(&app), "the modifier activates the cached target");
    set_open_modifier(&mut app, window, false);
    frame_hover(&mut app, window, pane, (0, 3));
    assert!(!active(&app), "releasing it deactivates the cached target");
    assert_eq!(hover_counts(&app), (3, 1, 2));
}

/// A probe that completes for an unchanged key is applied by the frame it requests with no new
/// detection and no duplicate probe, and a same-value repaint of the target's row detects once and
/// yields an equal key, so the authorization stands.
#[cfg(unix)]
#[test]
fn probe_completion_and_same_value_repaint_keep_the_cached_authorization() {
    let root = native_test_root().join(format!(
        "sonicterm-hover-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("notes.txt");
    std::fs::write(&path, b"notes").unwrap();
    let (mut app, window, pane, mailbox) = counted_hover_app(200, 4);
    let text = path.to_str().unwrap().to_owned();
    assert!(app.__test_advance_child_pane_parser(window, pane, text.as_bytes()));
    frame_hover(&mut app, window, pane, (0, 3));
    let request = mailbox.take_next().expect("the first frame submits a probe");
    let outcome = probe_candidates(&request.key.candidates, classify_local_target);
    let key = request.key.clone();
    app.handle_path_probe_finished(PathProbeResult {
        failure: outcome.as_ref().err().copied(),
        selection: outcome.ok(),
        request,
    });
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1), "the completion's frame reuses the detection");
    assert_eq!(drained_probes(&mailbox), 0, "and submits no duplicate probe");
    assert!(app.registry.windows[&window].path_probe.authorized(&key, true));
    let repaint = format!("\x1b[1;1H{text}");
    assert!(app.__test_advance_child_pane_parser(window, pane, repaint.as_bytes()));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (3, 2, 1), "a same-value repaint detects once");
    let fresh = match app.cell_target_at(window, pane, 0, 3).unwrap().target {
        ResolvedCellTarget::Path(fresh) => fresh,
        other => panic!("a path target, not {other:?}"),
    };
    assert_eq!(fresh, key, "the recomputed key is equal");
    assert!(
        app.registry.windows[&window].path_probe.authorized(&key, true),
        "authorization stands"
    );
    assert_eq!(drained_probes(&mailbox), 0);
    std::fs::remove_dir_all(root).unwrap();
}

/// Every input of a detection invalidates the cache on its own: each change below is followed by
/// one lookup of the same cell, which must detect again. A theme change is not an input, so the
/// lookup after it hits.
#[test]
fn each_detection_input_invalidates_the_cache() {
    type Change = fn(&mut App, WindowId, u64);
    let changes: [(&str, Change); 10] = [
        ("resize", |app, window, pane| {
            app.registry.windows[&window].panes[&pane].parser.lock().grid_mut().resize(41, 4);
        }),
        ("alt-screen enter", |app, window, pane| {
            assert!(app.__test_advance_child_pane_parser(window, pane, b"\x1b[?1049h"));
        }),
        ("cursor leave", |app, window, _| app.clear_target_hover(window)),
        ("pane hover invalidation", |app, window, _| {
            app.registry.windows.get_mut(&window).unwrap().invalidate_path_hover();
        }),
        ("clickable_local_targets", |app, _, _| {
            app.config.terminal.clickable_local_targets ^= true;
        }),
        ("clickable_bare_names", |app, _, _| app.config.terminal.clickable_bare_names ^= true),
        ("clickable_path_max_chars", |app, _, _| app.config.terminal.clickable_path_max_chars = 9),
        ("cwd revision", |app, window, pane| {
            assert!(app.__test_advance_child_pane_parser(
                window,
                pane,
                b"\x1b]7;file:///tmp\x1b\\"
            ));
        }),
        ("dependency row write", |app, window, pane| {
            assert!(app.__test_advance_child_pane_parser(window, pane, b"\x1b[1;30Hz"));
        }),
        ("history clear", |app, window, pane| {
            app.registry.windows[&window].panes[&pane].parser.lock().grid_mut().clear_scrollback();
        }),
    ];
    for (label, change) in changes {
        let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
        // Two rows of history, so the history clear has rows to drop.
        let output = b"one\r\ntwo\r\nhttps://example.com/\r\nfour\r\nfive";
        assert!(app.__test_advance_child_pane_parser(window, pane, output));
        frame_hover(&mut app, window, pane, (0, 3));
        frame_hover(&mut app, window, pane, (0, 3));
        assert_eq!(hover_counts(&app), (2, 1, 1), "{label}: warm");
        change(&mut app, window, pane);
        frame_hover(&mut app, window, pane, (0, 3));
        assert_eq!(hover_counts(&app).1, 2, "{label}: detects again");
    }
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
    assert!(app.__test_advance_child_pane_parser(window, pane, b"https://example.com/"));
    frame_hover(&mut app, window, pane, (0, 3));
    app.theme = Theme::default();
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1), "a theme change keeps the cached result");
}

/// Leaving the alternate screen invalidates the cache: the primary screen's rows are back on
/// display, so the next lookup detects again and resolves the primary screen's URL.
#[test]
fn alt_screen_exit_invalidates_the_cache() {
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
    let output = b"https://primary.example/\x1b[?1049h\x1b[1;1Hhttps://alternate.example/";
    assert!(app.__test_advance_child_pane_parser(window, pane, output));
    frame_hover(&mut app, window, pane, (0, 3));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1), "warm on the alternate screen");
    assert_eq!(
        app.registry.windows[&window].hovered_url.as_ref().unwrap().url,
        "https://alternate.example/"
    );
    assert!(app.__test_advance_child_pane_parser(window, pane, b"\x1b[?1049l"));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (3, 2, 1), "the exit detects again");
    assert_eq!(
        app.registry.windows[&window].hovered_url.as_ref().unwrap().url,
        "https://primary.example/"
    );
}

/// With history full and the view scrolled back, a line of output evicts the oldest history row:
/// the view keeps its text, but every absolute row index shifts, so the cache must not compare
/// stamps at the old indices. The eviction invalidates it and the next lookup detects again.
#[test]
fn history_eviction_while_scrolled_back_invalidates_the_cache() {
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
    let parser = Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
    parser.lock().grid_mut().set_scrollback_limit(10);
    let lines: String = (0..20).map(|line| format!("https://example.com/{line:02}\r\n")).collect();
    assert!(app.__test_advance_child_pane_parser(window, pane, lines.as_bytes()));
    let evicted_before = parser.lock().grid().scrollback_evicted();
    assert!(evicted_before > 0, "the fixture fills history");
    app.registry
        .windows
        .get_mut(&window)
        .unwrap()
        .panes
        .get_mut(&pane)
        .unwrap()
        .pin_viewport_top(Some(2));
    frame_hover(&mut app, window, pane, (0, 3));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1), "warm while scrolled back");
    let hovered = app.registry.windows[&window].hovered_url.as_ref().unwrap().url.clone();
    assert!(app.__test_advance_child_pane_parser(window, pane, b"https://example.com/new\r\n"));
    assert_eq!(parser.lock().grid().scrollback_evicted(), evicted_before + 1, "one row evicted");
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (3, 2, 1), "the eviction detects again");
    assert_eq!(
        app.registry.windows[&window].hovered_url.as_ref().unwrap().url,
        hovered,
        "the anchored view still shows, and resolves, the same row"
    );
}

/// The child-window frame path, `refresh_target_hover_from_parsers` with the held parser both
/// redraw adapters pass it, reuses the cache while nothing changes. Moving another tab out of the
/// window completes a topology change, which clears the cache, so the next frame detects again.
#[test]
fn the_child_frame_path_uses_the_cache_and_a_tab_transfer_invalidates_it() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.force_frame_counters_on().expect("no window exists yet");
    let window = app.__test_seed_child_window(&["moved", "pointed"]);
    let target = app.__test_seed_child_window(&["target"]);
    // A 400 × 80 px viewport of 10 × 20 px cells is a 40 × 4 grid with no renderer.
    let viewport = sonicterm_ui::pane::Rect::new(0.0, 0.0, 400.0, 80.0);
    for id in [window, target] {
        assert!(app.__test_set_child_pane_viewport(id, viewport, 10.0, 20.0));
    }
    let child = &app.registry.windows[&window];
    assert_eq!(child.tabs.active_index(), 1, "the last seeded tab is active");
    let pane = child.tab_states[1].active_pane;
    for pane_state in app.registry.windows[&window].panes.values() {
        pane_state.parser.lock().grid_mut().resize(40, 4);
    }
    assert!(app.__test_advance_child_pane_parser(window, pane, b"https://example.com/"));
    // The pointer rests on row 0, column 3 of the pointed pane.
    app.registry.windows.get_mut(&window).unwrap().cursor_pos = (35.0, 10.0);
    let frame = |app: &mut App| {
        let parser = Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
        let guard = parser.lock();
        app.refresh_target_hover_from_parsers(window, [(pane, &*guard)]);
    };
    frame(&mut app);
    frame(&mut app);
    assert_eq!(hover_counts(&app), (2, 1, 1), "the frame path reuses the cache");
    assert_eq!(
        app.registry.windows[&window].hovered_url.as_ref().unwrap().url,
        "https://example.com/"
    );
    app.transfer_tab(Some(window), 0, Some(target), 1).expect("the inactive tab moves");
    assert_eq!(
        app.registry.windows[&window].tab_states[0].active_pane, pane,
        "the pointed tab stays"
    );
    assert!(
        app.registry.windows[&window].hover_detection.is_empty(),
        "the transfer cleared the cache"
    );
    frame(&mut app);
    frame(&mut app);
    assert_eq!(hover_counts(&app), (4, 2, 2), "detects once after the transfer, then reuses");
}

/// Authorization is revoked through the cache: a probed, authorized path whose row is rewritten
/// to a different path is detected again on the next frame, the old key is no longer authorized,
/// and exactly one probe is submitted, for the new path.
#[cfg(unix)]
#[test]
fn rewriting_an_authorized_path_revokes_it_through_the_cache() {
    let root = native_test_root().join(format!(
        "sonicterm-hover-revoke-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let (first_path, second_path) = (root.join("first.txt"), root.join("other.txt"));
    for path in [&first_path, &second_path] {
        std::fs::write(path, b"notes").unwrap();
    }
    let (first_text, second_text) =
        (first_path.to_str().unwrap().to_owned(), second_path.to_str().unwrap().to_owned());
    let (mut app, window, pane, mailbox) = counted_hover_app(200, 4);
    assert!(app.__test_advance_child_pane_parser(window, pane, first_text.as_bytes()));
    frame_hover(&mut app, window, pane, (0, 3));
    let request = mailbox.take_next().expect("the first frame submits a probe");
    let outcome = probe_candidates(&request.key.candidates, classify_local_target);
    let first_key = request.key.clone();
    app.handle_path_probe_finished(PathProbeResult {
        failure: outcome.as_ref().err().copied(),
        selection: outcome.ok(),
        request,
    });
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1), "the completion's frame reuses the detection");
    assert!(app.registry.windows[&window].path_probe.authorized(&first_key, true));
    let submitted_before = app.frame_counters.as_ref().unwrap().hover.probes_submitted;

    let rewrite = format!("\x1b[1;1H{second_text}\x1b[K");
    assert!(app.__test_advance_child_pane_parser(window, pane, rewrite.as_bytes()));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (3, 2, 1), "the rewritten row detects again");
    assert!(
        !app.registry.windows[&window].path_probe.authorized(&first_key, true),
        "the old path's key is no longer authorized"
    );
    let second_request = mailbox.take_next().expect("the new path submits a probe");
    assert_ne!(second_request.key, first_key);
    assert!(
        second_request.key.candidates.iter().any(|candidate| candidate.display() == second_text),
        "the probe is for the new path"
    );
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(drained_probes(&mailbox), 0, "exactly one new probe");
    assert_eq!(app.frame_counters.as_ref().unwrap().hover.probes_submitted, submitted_before + 1);
    std::fs::remove_dir_all(root).unwrap();
}

/// Authorization is revoked through the cache on every platform, Windows included: a relative path
/// resolved against the pane's OSC 7 directory and authorized by the platform classifier is
/// detected again once its row is rewritten to another file, the old key loses its authorization,
/// and exactly one probe is submitted, for the new path.
#[test]
fn rewriting_an_authorized_relative_path_revokes_it_through_the_cache() {
    let root = native_test_root().join(format!(
        "sonicterm-hover-revoke-relative-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(root.join("notes")).unwrap();
    let (first_text, second_text) = ("notes/first.txt", "notes/other.txt");
    for relative in [first_text, second_text] {
        std::fs::write(root.join(relative), b"notes").unwrap();
    }
    // File URIs carry a slash-prefixed drive path on Windows.
    let uri_path = if cfg!(windows) {
        PathBuf::from(format!("/{}", root.to_str().unwrap().replace('\\', "/")))
    } else {
        root.clone()
    };
    let cwd = local_file_uri(&uri_path).unwrap();
    let (mut app, window, pane, mailbox) = counted_hover_app(80, 4);
    let first_output = format!("\x1b]7;{cwd}\x1b\\{first_text}");
    assert!(app.__test_advance_child_pane_parser(window, pane, first_output.as_bytes()));
    frame_hover(&mut app, window, pane, (0, 3));
    let request = mailbox.take_next().expect("the first frame submits a probe");
    let outcome = probe_candidates(&request.key.candidates, classify_local_target);
    assert_eq!(
        outcome.as_ref().map(|selection| selection.candidate.resolved_path.clone()),
        Ok(root.join(first_text)),
        "the platform classifier authorizes the first file"
    );
    let first_key = request.key.clone();
    app.handle_path_probe_finished(PathProbeResult {
        failure: outcome.as_ref().err().copied(),
        selection: outcome.ok(),
        request,
    });
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (2, 1, 1), "the completion's frame reuses the detection");
    assert!(app.registry.windows[&window].path_probe.authorized(&first_key, true));
    let submitted_before = app.frame_counters.as_ref().unwrap().hover.probes_submitted;

    let rewrite = format!("\x1b[1;1H{second_text}\x1b[K");
    assert!(app.__test_advance_child_pane_parser(window, pane, rewrite.as_bytes()));
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(hover_counts(&app), (3, 2, 1), "the rewritten row detects again");
    assert!(
        !app.registry.windows[&window].path_probe.authorized(&first_key, true),
        "the old path's key is no longer authorized"
    );
    let second_request = mailbox.take_next().expect("the new path submits a probe");
    assert_ne!(second_request.key, first_key);
    assert_eq!(
        probe_candidates(&second_request.key.candidates, classify_local_target)
            .map(|selection| selection.candidate.resolved_path),
        Ok(root.join(second_text)),
        "the probe is for the new path"
    );
    frame_hover(&mut app, window, pane, (0, 3));
    assert_eq!(drained_probes(&mailbox), 0, "exactly one new probe");
    assert_eq!(app.frame_counters.as_ref().unwrap().hover.probes_submitted, submitted_before + 1);
    std::fs::remove_dir_all(root).unwrap();
}

/// The cache holds one entry per window: another cell (a font or DPI change moves the pointer to
/// one), another pane, another view top or another window each detect, and each window keeps its
/// own entry, so returning to a window's cell hits.
#[test]
fn the_cache_is_one_entry_per_window_keyed_by_cell_pane_and_view() {
    let (mut app, first, first_pane, _mailbox) = counted_hover_app(40, 4);
    let second = app.__test_seed_child_window(&["second", "tab"]);
    let panes = app.__test_child_pane_ids(second).unwrap();
    let output: &[u8] = b"one\r\ntwo\r\nhttps://example.com/\r\nfour\r\nfive\r\nsix";
    assert!(app.__test_advance_child_pane_parser(first, first_pane, output));
    for pane in &panes {
        app.registry.windows[&second].panes[pane].parser.lock().grid_mut().resize(40, 4);
        assert!(app.__test_advance_child_pane_parser(second, *pane, output));
    }
    frame_hover(&mut app, first, first_pane, (0, 3));
    frame_hover(&mut app, second, panes[0], (0, 3));
    assert_eq!(hover_counts(&app), (2, 2, 0), "each window detects for itself");
    frame_hover(&mut app, first, first_pane, (0, 3));
    frame_hover(&mut app, second, panes[0], (0, 3));
    assert_eq!(hover_counts(&app), (4, 2, 2), "and keeps its own entry");
    frame_hover(&mut app, first, first_pane, (0, 4));
    assert_eq!(hover_counts(&app).1, 3, "another cell detects");
    if let Some(other_pane) = panes.get(1) {
        frame_hover(&mut app, second, *other_pane, (0, 3));
        assert_eq!(hover_counts(&app).1, 4, "another pane detects");
    }
    let before = hover_counts(&app).1;
    frame_hover_at(&mut app, first, first_pane, (0, 3), Some(0));
    assert_eq!(hover_counts(&app).1, before + 1, "another view top detects");
}

/// A history row survives reset but its OSC 8 destination does not. The cached hover must
/// agree with an uncached lookup even when no character or viewport coordinate changed.
#[test]
fn live_history_link_hover_tracks_registry_reset() {
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
    let parser = std::sync::Arc::clone(&app.registry.windows[&window].panes[&pane].parser);
    let mut guard = parser.lock();
    guard.advance(b"\x1b]8;;https://shown.example/\x07label\x1b]8;;\x07\r\n\r\n\r\n\r\n");
    let stamp = guard.grid().row_content_seq_at_abs(0).unwrap();
    let link = guard.grid().row_at_abs(0).unwrap()[1].hyperlink().unwrap();
    assert!(guard.hyperlinks().lookup(link).is_some());
    let shown = app.cell_target_from_parser(window, pane, 0, 1, &guard, Some(0));
    assert_eq!(shown.as_ref().unwrap().display, "https://shown.example/");
    for _ in 0..2 {
        assert_eq!(app.hover_target_from_parser(window, pane, 0, 1, &guard, Some(0)), shown);
    }
    assert_eq!(hover_counts(&app), (2, 1, 1));
    guard.advance(b"\x1bc");
    assert_eq!(guard.grid().row_content_seq_at_abs(0), Some(stamp));
    assert_eq!(guard.grid().row_at_abs(0).unwrap()[1].hyperlink(), Some(link));
    assert!(guard.hyperlinks().lookup(link).is_none());
    let current = app.cell_target_from_parser(window, pane, 0, 1, &guard, Some(0));
    assert!(current.is_none());
    let cached = app.hover_target_from_parser(window, pane, 0, 1, &guard, Some(0));
    assert_eq!(cached, current, "lookups/detections/hits: {:?}", hover_counts(&app));
    assert_eq!(hover_counts(&app), (3, 2, 1));
    // The miss depends on this exact unresolved ID. A reader which still resolves it must
    // not inherit the miss, even though every row stamp on the display matches.
    let context = DetectionContext {
        pane_id: pane,
        pointed: (0, 1),
        view_top: 0,
        rows_below: true,
        scrollback_evicted: guard.grid().scrollback_evicted(),
        screen_epoch: guard.grid().screen_epoch(),
        size_generation: guard.grid().size_generation(),
        alt_screen: false,
        cwd_revision: guard.cwd_revision(),
        clickable_local_targets: app.config.terminal.clickable_local_targets,
        clickable_bare_names: app.config.terminal.clickable_bare_names,
        clickable_path_max_chars: app.config.terminal.effective_clickable_path_max_chars(),
    };
    let cache = &app.registry.windows[&window].hover_detection;
    assert_eq!(cache.lookup(&context, guard.grid(), |_| false), Some(None));
    assert!(cache.lookup(&context, guard.grid(), |id| id == link).is_none());
    // Unrelated new registry entries must neither revive this ID nor prevent a negative hit.
    guard.advance(b"\x1b]8;;https://other.example/\x07other\x1b]8;;\x07");
    let (target, reads) = frame_rows::read_observer::observe(|| {
        app.hover_target_from_parser(window, pane, 0, 1, &guard, Some(0))
    });
    assert_eq!(target, None);
    assert!(reads.is_empty());
    assert_eq!(hover_counts(&app), (4, 2, 2));
}

/// An OSC 8 link rewritten with the same label and a different destination is detected again and
/// resolves to the new destination: the rewrite restamps the row, so no hyperlink id has to join
/// the key.
#[test]
fn an_osc8_link_with_the_same_label_and_a_new_destination_detects_again() {
    let (mut app, window, pane, _mailbox) = counted_hover_app(40, 4);
    let link = |uri: &str| format!("\x1b[1;1H\x1b]8;;{uri}\x1b\\label\x1b]8;;\x1b\\");
    assert!(app.__test_advance_child_pane_parser(
        window,
        pane,
        link("https://a.example/").as_bytes()
    ));
    frame_hover(&mut app, window, pane, (0, 2));
    assert_eq!(
        app.registry.windows[&window].hovered_url.as_ref().unwrap().url,
        "https://a.example/"
    );
    assert!(app.__test_advance_child_pane_parser(
        window,
        pane,
        link("https://b.example/").as_bytes()
    ));
    frame_hover(&mut app, window, pane, (0, 2));
    assert_eq!(hover_counts(&app), (2, 2, 0));
    assert_eq!(
        app.registry.windows[&window].hovered_url.as_ref().unwrap().url,
        "https://b.example/"
    );
}

/// Span mapping by binary search returns what the linear scans it replaced return, on a recorded-
/// wrap line of exactly 16 KiB (the cap) whose spaced tokens give many candidates per cell: each
/// mapping helper asserts its result against the linear scan under tests, at every pointed cell.
#[test]
fn span_mapping_matches_the_linear_scan_on_a_full_sixteen_kib_line() {
    let (cols, rows) = (512_u16, 32_u16);
    let mut grid = Grid::new(cols, rows);
    let unit = "./ab cd ef gh ij kl mn op ";
    let text = unit.repeat(usize::from(cols) * usize::from(rows) / unit.len() + 1);
    for character in text.chars().take(usize::from(cols) * usize::from(rows)) {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    let mut most_candidates = 0;
    for col in (0..cols).step_by(7) {
        let pointed = AbsoluteCell { row: 16, col };
        if let Some(scan) = logical_path_scan_at_cell(&grid, 0, pointed, PathStyle::Posix, true) {
            assert!(scan
                .candidates
                .iter()
                .all(|candidate| candidate.spans.iter().any(|span| span.contains(pointed))));
            most_candidates = most_candidates.max(scan.candidates.len());
        }
    }
    assert!(most_candidates >= 8, "the line offers many candidates per cell: {most_candidates}");
}
