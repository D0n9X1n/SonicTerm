use std::sync::atomic::Ordering;

use super::*;
use crate::app::redraw::{FrameSettlement, RedrawCause};

/// A main window plus a visible child window whose tab 0 is active and tab 1 is in the background.
fn owners() -> (App, WindowId, WindowId) {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child", "background"]);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    (app, main, child)
}

/// Native redraw asks made so far on this test thread.
fn native_requests() -> u64 {
    crate::app::window_state::window_redraw_requests()
}

/// The pane shown by tab `tab_index` of window `id`.
fn tab_pane(app: &App, id: WindowId, tab_index: usize) -> u64 {
    app.registry.windows[&id].tab_states[tab_index].active_pane
}

/// Parse `bytes` as the pane's VT worker would: publish the batch and bump its output generation.
fn worker_batch(app: &App, id: WindowId, pane_id: u64, bytes: &[u8]) -> Vec<Vec<u8>> {
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(
        &app.registry.windows[&id].panes[&pane_id],
    );
    let mut replies = Vec::new();
    crate::app::spawn_pane::process_pane_vt_batch_and_publish(
        &handles,
        bytes,
        None,
        &mut None,
        &mut crate::app::spawn_pane::SyncLatch::default(),
        None,
        |reply| replies.push(reply),
    );
    replies
}

/// Flush the pane's output as its worker does; returns the windows it queued an event for.
fn worker_flush(app: &App, id: WindowId, pane_id: u64) -> Vec<WindowId> {
    let pane = &app.registry.windows[&id].panes[&pane_id];
    let mut queued = Vec::new();
    crate::app::spawn_pane::send_output_redraw(
        &pane.redraw_target,
        &pane.output_outstanding,
        None,
        Instant::now,
        |window| {
            queued.push(window);
            true
        },
    );
    queued
}

/// Settle one frame of `id` as a presented redraw would, acknowledging its pane generations.
fn present(app: &mut App, id: WindowId) {
    let snapshot = app.snapshot_window_redraw(id).unwrap();
    app.finish_window_redraw(id, &snapshot, FrameSettlement::Presented, Instant::now());
}

/// A title change, a bell and a reply-only batch in the active tab each advance the visible
/// generation, so servicing the pane's output event requests one frame for each.
#[test]
fn active_tab_title_bell_and_reply_only_output_each_request_a_frame() {
    for (name, bytes) in
        [("title", &b"\x1b]2;fresh title\x07"[..]), ("bell", b"\x07"), ("reply only", b"\x1b[c")]
    {
        let (mut app, _, child) = owners();
        let pane = tab_pane(&app, child, 0);
        *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
        let replies = worker_batch(&app, child, pane, bytes);
        if name == "reply only" {
            assert!(!replies.is_empty(), "the DA1 query produces a reply");
        }
        assert_eq!(worker_flush(&app, child, pane), [child], "{name}");
        let before = native_requests();
        app.service_output_event(
            OutputEvent::Pane { window_id: child, pane_id: pane },
            Instant::now(),
        );
        assert_eq!(native_requests() - before, 1, "{name}");
        assert!(app.registry.windows[&child].redraw.request_in_flight, "{name}");
    }
}

/// Output that lands in a background tab is kept in the grid and its OSC title in the parser;
/// switching to that tab marks a topology cause, and the frame the child redraw assembles shows
/// both. A headless app has no renderer, where the child redraw returns before it collects, so
/// this follows the same production steps up to glyph emission: visible-frame sources, collection,
/// viewport reconciliation, the title refresh on the window's own tab bar, and `PaneRender`s.
#[test]
fn switching_to_a_background_tab_shows_its_latest_output_and_title() {
    use std::collections::{BTreeSet, HashMap};
    let (mut app, _, child) = owners();
    let pane = tab_pane(&app, child, 1);
    *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
    worker_batch(&app, child, pane, b"\x1b]2;background title\x07latest line");
    worker_flush(&app, child, pane);
    app.service_output_event(OutputEvent::Pane { window_id: child, pane_id: pane }, Instant::now());
    // Clean before the switch, so the dirt the frame reads below is the switch's own.
    app.registry.windows[&child].panes[&pane].parser.lock().grid_mut().clear_dirty();
    let topology = app.registry.windows[&child].redraw.cause_generation(RedrawCause::Topology);

    assert!(app.__test_invoke_activate_tab_in_child(child, 1));
    assert!(app.registry.windows[&child].redraw.cause_generation(RedrawCause::Topology) > topology);

    let rect = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
    let sources = app.child_visible_frame_sources(child, rect).expect("valid owner");
    assert_eq!((sources.tab_index, sources.active_id()), (1, pane));
    let crate::app::visible_frame::HeldVisibleFrame { snapshot, mut guards, mut images, .. } =
        sources.try_collect(|| app.snapshot_window_redraw(child)).expect("uncontended");
    let window = app.registry.windows.get_mut(&child).unwrap();
    let viewports = sources.reconcile_viewports(&mut window.panes, &guards).expect("owner");
    crate::app::refresh_active_tab_title(
        &mut window.tabs,
        pane,
        &window.panes[&pane],
        &guards[sources.active_pos].1,
        sources.tab_index,
    );
    assert!(window.tabs.active().unwrap().title.contains("background title"));
    let renders = crate::app::visible_frame::pane_renders(
        &mut guards,
        &mut images,
        &viewports,
        pane,
        &BTreeSet::new(),
        &HashMap::new(),
    );
    let render = renders.iter().find(|render| render.id == pane).expect("switched-to pane");
    assert!(render.is_active);
    assert!(render.grid.dirty_count() > 0, "the switch dirtied the pane the frame redraws");
    let row: String = render.grid.row_at_abs(0).unwrap().iter().map(|cell| cell.ch).collect();
    assert!(row.starts_with("latest line"), "{row:?}");
    drop(renders);
    drop(guards);
    app.finish_window_redraw(
        child,
        &snapshot.expect("snapshot"),
        FrameSettlement::Presented,
        Instant::now(),
    );
    let state = &app.registry.windows[&child].panes[&pane];
    assert_eq!(state.observed_output_generation, state.output_generation.load(Ordering::Acquire));
}

/// The public hooks the Windows real-renderer test drives: tab panes in tab order, a worker-style
/// publish that queues one event and coalesces the next until it is serviced, and the active
/// tab's title as the redraw path leaves it.
#[test]
fn public_output_hooks_imitate_the_worker_and_read_the_active_title() {
    let (mut app, _, child) = owners();
    let panes = app.__test_window_tab_panes(child).unwrap();
    assert_eq!(panes, [tab_pane(&app, child, 0), tab_pane(&app, child, 1)]);
    assert_eq!(app.__test_publish_pane_output(child, panes[1], b"x"), [child]);
    assert!(app.__test_publish_pane_output(child, panes[1], b"y").is_empty(), "coalesced");
    assert_eq!(
        app.registry.windows[&child].panes[&panes[1]].output_generation.load(Ordering::Acquire),
        2
    );
    app.service_output_event(
        OutputEvent::Pane { window_id: child, pane_id: panes[1] },
        Instant::now(),
    );
    assert_eq!(app.__test_publish_pane_output(child, panes[1], b"z"), [child], "acknowledged");
    assert!(app.__test_publish_pane_output(child, 0, b"z").is_empty(), "no such pane");
    assert_eq!(
        app.__test_window_active_tab_title(child),
        app.registry.windows[&child].tabs.active().map(|tab| tab.title.clone())
    );
}

/// The worker's token swap may come before or after the event loop's acknowledgement; either way
/// the queued or a fresh event is serviced after the generation was bumped, and the latest
/// generation is shown.
#[test]
fn both_orders_of_worker_swap_and_acknowledgement_show_the_latest_output() {
    for swap_before_acknowledgement in [true, false] {
        let (mut app, _, child) = owners();
        let pane = tab_pane(&app, child, 0);
        *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
        worker_batch(&app, child, pane, b"first");
        assert_eq!(worker_flush(&app, child, pane), [child]);
        let event = OutputEvent::Pane { window_id: child, pane_id: pane };
        if swap_before_acknowledgement {
            worker_batch(&app, child, pane, b"second");
            assert!(worker_flush(&app, child, pane).is_empty(), "coalesced into the queued event");
            app.service_output_event(event, Instant::now());
        } else {
            app.service_output_event(event, Instant::now());
            present(&mut app, child);
            worker_batch(&app, child, pane, b"second");
            assert_eq!(worker_flush(&app, child, pane), [child], "the acknowledged token sends");
            app.service_output_event(event, Instant::now());
        }
        assert!(
            app.registry.windows[&child].redraw.request_in_flight,
            "the latest output requests a frame"
        );
        present(&mut app, child);
        let window = &app.registry.windows[&child];
        let latest = window.panes[&pane].output_generation.load(Ordering::Acquire);
        assert_eq!(latest, 2);
        assert_eq!(window.panes[&pane].observed_output_generation, latest);
        assert!(!window.panes[&pane].output_outstanding.load(Ordering::Acquire));
    }
}

/// A worker flush that lands at the pause point between the acknowledgement and the visible-output
/// check finds the token clear and sends a fresh event, and servicing it shows the latest output.
/// Were the acknowledgement after the check, that flush would coalesce into the serviced event.
#[test]
fn a_flush_between_acknowledgement_and_check_sends_a_fresh_event() {
    use std::cell::RefCell;
    let (mut app, _, child) = owners();
    let pane = tab_pane(&app, child, 0);
    *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
    worker_batch(&app, child, pane, b"first");
    assert_eq!(worker_flush(&app, child, pane), [child]);
    let state = &app.registry.windows[&child].panes[&pane];
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(state);
    let (target, outstanding) = (state.redraw_target.clone(), state.output_outstanding.clone());
    let queued = std::rc::Rc::new(RefCell::new(Vec::new()));
    let hook_queued = std::rc::Rc::clone(&queued);
    super::pause_after_acknowledge(move || {
        crate::app::spawn_pane::process_pane_vt_batch_and_publish(
            &handles,
            b"second",
            None,
            &mut None,
            &mut crate::app::spawn_pane::SyncLatch::default(),
            None,
            |_| {},
        );
        crate::app::spawn_pane::send_output_redraw(
            &target,
            &outstanding,
            None,
            Instant::now,
            |window| {
                hook_queued.borrow_mut().push(window);
                true
            },
        );
    });
    let event = OutputEvent::Pane { window_id: child, pane_id: pane };

    app.service_output_event(event, Instant::now());

    assert_eq!(*queued.borrow(), [child], "the flush after the acknowledgement sends");
    assert!(app.registry.windows[&child].redraw.request_in_flight);
    present(&mut app, child);
    app.service_output_event(event, Instant::now());
    present(&mut app, child);
    let state = &app.registry.windows[&child].panes[&pane];
    assert_eq!(state.output_generation.load(Ordering::Acquire), 2);
    assert_eq!(state.observed_output_generation, 2, "the latest output is shown");
    assert!(!state.output_outstanding.load(Ordering::Acquire));
}

/// An output event queued before its pane's tab moves to another window is acknowledged on the
/// pane and requests a frame from the window that owns the pane now, never from the old owner.
#[test]
fn output_event_queued_before_a_transfer_requests_only_the_new_owner() {
    let (mut app, main, child) = owners();
    let pane = tab_pane(&app, main, 0);
    *app.registry.windows[&main].panes[&pane].redraw_target.lock() = Some(main);
    worker_batch(&app, main, pane, b"moved");
    assert_eq!(worker_flush(&app, main, pane), [main]);
    // A headless destination needs explicit geometry to accept a tab.
    app.registry.windows.get_mut(&child).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 500.0), 10.0, 20.0));
    app.transfer_tab(None, 0, Some(child), 2).unwrap();
    let main_causes = app.registry.windows[&main].redraw.snapshot();
    let main_output = app.registry.windows[&main].redraw.cause_generation(RedrawCause::Output);
    let child_output = app.registry.windows[&child].redraw.cause_generation(RedrawCause::Output);
    app.registry.windows.get_mut(&child).unwrap().redraw.request_in_flight = false;

    app.service_output_event(OutputEvent::Pane { window_id: main, pane_id: pane }, Instant::now());

    assert!(!app.registry.windows[&child].panes[&pane].output_outstanding.load(Ordering::Acquire));
    assert_eq!(
        app.registry.windows[&main].redraw.snapshot(),
        main_causes,
        "the old owner is untouched"
    );
    assert_eq!(
        app.registry.windows[&main].redraw.cause_generation(RedrawCause::Output),
        main_output
    );
    assert!(
        app.registry.windows[&child].redraw.cause_generation(RedrawCause::Output) > child_output
    );
    assert!(app.registry.windows[&child].redraw.request_in_flight);
}

/// A late output event for a pane retired after its worker cloned the redraw target finds no pane
/// and does nothing: no frame request and no cause in any window.
#[test]
fn late_output_event_for_a_retired_pane_does_nothing() {
    let (mut app, main, child) = owners();
    let pane = tab_pane(&app, child, 0);
    *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
    worker_batch(&app, child, pane, b"last words");
    let cloned_target = *app.registry.windows[&child].panes[&pane].redraw_target.lock();
    let retired = app.registry.windows.get_mut(&child).unwrap().panes.detach(pane).unwrap();
    app.retire_pane(retired);
    let causes = [main, child].map(|id| app.registry.windows[&id].redraw.snapshot());
    let before = native_requests();

    app.service_output_event(
        OutputEvent::Pane { window_id: cloned_target.unwrap(), pane_id: pane },
        Instant::now(),
    );

    assert_eq!(native_requests(), before);
    assert_eq!([main, child].map(|id| app.registry.windows[&id].redraw.snapshot()), causes);
    assert!(!app.registry.windows[&child].redraw.request_in_flight);
}

/// Whether the variant use at `offset` in `code` is a match pattern: after its fields, `=>` or
/// `|` follows.
fn is_pattern(code: &str, offset: usize) -> bool {
    let rest = &code[offset..];
    let after_name = rest
        .find(|character: char| {
            !(character.is_alphanumeric() || character == '_' || character == ':')
        })
        .unwrap_or(rest.len());
    let mut tail = rest[after_name..].trim_start();
    if let Some(open) =
        tail.chars().next().filter(|character| *character == '{' || *character == '(')
    {
        let close = if open == '{' { '}' } else { ')' };
        let mut depth = 0usize;
        for (index, character) in tail.char_indices() {
            if character == open {
                depth += 1;
            } else if character == close {
                depth -= 1;
                if depth == 0 {
                    tail = tail[index + 1..].trim_start();
                    break;
                }
            }
        }
    }
    tail.starts_with("=>") || tail.starts_with('|')
}

/// Each output-event variant `text` builds (not matches), once per construction, in code only.
fn output_event_builders(text: &str) -> Vec<&'static str> {
    let (_, code) = crate::app::source_scan_support::code_views(text);
    let mut builders = Vec::new();
    for variant in ["UserEvent::PaneOutput", "UserEvent::RequestRedraw"] {
        for (offset, _) in code.match_indices(variant) {
            if !is_pattern(&code, offset) {
                builders.push(variant);
            }
        }
    }
    builders
}

/// Sources whose real code builds one `RequestRedraw` after a literal or comment that a naive
/// scan misreads, and sources whose only mention is inside a comment or literal.
const BUILDER_FIXTURES: [(&str, &str, usize); 7] = [
    (
        "escaped quote char literal",
        "fn case() {\n    let quote = '\\\"';\n    send(UserEvent::RequestRedraw(window));\n}\n",
        1,
    ),
    (
        "raw string with a quote inside",
        "fn case() {\n    let text = r#\"say \"hi\"\"#;\n    send(UserEvent::RequestRedraw(window));\n}\n",
        1,
    ),
    (
        "nested block comment",
        "fn case() {\n    /* outer /* inner */ UserEvent::RequestRedraw(window) */\n}\n",
        0,
    ),
    (
        "send inside a raw string",
        "fn case() {\n    let text = r#\"UserEvent::RequestRedraw(window)\"#;\n}\n",
        0,
    ),
    (
        "send inside a line comment",
        "fn case() {\n    // send(UserEvent::RequestRedraw(window));\n}\n",
        0,
    ),
    (
        "CRLF line endings",
        "fn case() {\r\n    // a comment\r\n    send(UserEvent::RequestRedraw(window));\r\n}\r\n",
        1,
    ),
    (
        "match pattern only",
        "fn case(event: UserEvent) {\n    match event {\n        UserEvent::PaneOutput { pane_id, .. } => drop(pane_id),\n        _ => {}\n    }\n}\n",
        0,
    ),
];

/// The builder scan finds every real construction and none hidden in comments or literals,
/// whatever literal or comment precedes it and whatever the line endings.
#[test]
fn builder_scan_sees_only_real_constructions() {
    let mut wrong = Vec::new();
    for (name, source, expected) in BUILDER_FIXTURES {
        let found = output_event_builders(source).len();
        if found != expected {
            wrong.push(format!("{name}: found {found}, expected {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Both output arms of `do_user_event` call only `service_output_event`; in the app sources a
/// `PaneOutput` is built only by the VT worker in `spawn_pane.rs` and no `RequestRedraw` is built.
#[test]
fn output_arms_route_only_through_the_service_and_only_the_worker_builds_pane_output() {
    let (_, event_loop) = crate::app::source_scan_support::code_views(concat!(
        include_str!("event_loop.rs"),
        "\n",
        include_str!("event_loop_wait.rs")
    ));
    for variant in ["UserEvent::RequestRedraw", "UserEvent::PaneOutput"] {
        let start = event_loop.find(variant).unwrap_or_else(|| panic!("{variant} arm"));
        let arrow = start + event_loop[start..].find("=>").unwrap() + 2;
        let body = event_loop[arrow..].trim_start();
        let end = if body.starts_with('{') {
            let mut depth = 0usize;
            body.char_indices()
                .find(|(_, character)| {
                    match character {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })
                .map_or(body.len(), |(index, _)| index + 1)
        } else {
            body.find(',').unwrap_or(body.len())
        };
        let body = &body[..end];
        assert_eq!(body.matches("self.").count(), 1, "{variant} arm: {body}");
        assert!(body.contains("self.service_output_event("), "{variant} arm: {body}");
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![root.clone()];
    let mut builders = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") {
                continue;
            }
            for variant in output_event_builders(&std::fs::read_to_string(&path).unwrap()) {
                builders.push(format!("{name}: {variant}"));
            }
        }
    }
    builders.sort();
    assert_eq!(builders, ["spawn_pane_output.rs: UserEvent::PaneOutput"]);
}

/// `owners()` with the alerts segment listed on the child window's strip.
fn alerting_owners() -> (App, WindowId, WindowId) {
    let (mut app, main, child) = owners();
    app.registry.windows.get_mut(&child).unwrap().alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings::default());
    (app, main, child)
}

/// Service the pane's output event as the event loop would.
fn service(app: &mut App, child: WindowId, pane_id: u64) {
    app.service_output_event(OutputEvent::Pane { window_id: child, pane_id }, Instant::now());
}

/// Rules 1 and 3: a bell in a hidden tab marks it once; a bell in the visible tab of the focused
/// window marks nothing, and is never replayed; visiting clears the mark. A bell is taken when it
/// arrives, so one rung while its source is off marks nothing, even once the source is back.
#[test]
fn bell_marks_a_hidden_tab_until_it_is_visited() {
    let (mut app, _main, child) = alerting_owners();
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    let (active, hidden) = (tab_pane(&app, child, 0), tab_pane(&app, child, 1));
    let listed = app.registry.windows[&child].alert_settings;
    let quiet =
        listed.map(|alerts| sonicterm_cfg::status_line::AlertsSettings { bell: false, ..alerts });
    app.registry.windows.get_mut(&child).unwrap().alert_settings = quiet;
    worker_batch(&app, child, hidden, b"\x07");
    service(&mut app, child, hidden);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "source off");
    app.registry.windows.get_mut(&child).unwrap().alert_settings = listed;
    service(&mut app, child, hidden);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "never later");
    worker_batch(&app, child, hidden, b"\x07\x07\x07");
    assert_eq!(
        app.registry.windows[&child].panes[&hidden].bells.load(Ordering::Relaxed),
        2,
        "one per batch"
    );
    service(&mut app, child, hidden);
    assert!(app.registry.windows[&child].tabs.tabs()[1].marks.bell);

    worker_batch(&app, child, active, b"\x07");
    service(&mut app, child, active);
    assert!(
        !app.registry.windows[&child].tabs.tabs()[0].marks.is_marked(),
        "the active tab is never marked"
    );
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "visited");
    service(&mut app, child, active);
    assert!(!app.registry.windows[&child].tabs.tabs()[0].marks.is_marked(), "a ring the user saw");
}

/// Without alert settings nothing is marked; an OSC 9 notification's OSC-terminating BEL is not a
/// bell, nor is a ConEmu `9;4`, so output service never marks them (notifications mark elsewhere).
#[test]
fn osc_9_and_unlisted_alerts_mark_nothing() {
    let (mut app, _main, child) = owners();
    let hidden = tab_pane(&app, child, 1);
    worker_batch(&app, child, hidden, b"\x07");
    service(&mut app, child, hidden);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "alerts not listed");

    let (mut app, _main, child) = alerting_owners();
    let hidden = tab_pane(&app, child, 1);
    for sequence in [&b"\x1b]9;4;1;50\x07"[..], b"\x1b]9;1;100\x07", b"\x1b]9;build done\x07"] {
        worker_batch(&app, child, hidden, sequence);
        service(&mut app, child, hidden);
    }
    assert_eq!(app.registry.windows[&child].panes[&hidden].bells.load(Ordering::Relaxed), 0);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked());
}

/// Rule 1 and A14: a command that ran at least `min_secs` and ended in a hidden tab marks it with
/// its duration; a shorter one marks nothing. A command end queued before a visit is drained as
/// seen only when the window is visible; the same visit in an unfocused window marks it.
#[test]
fn finished_command_marks_a_hidden_tab_after_min_secs() {
    use sonicterm_vt::vt::CommandEvent;
    let (mut app, _main, child) = alerting_owners();
    let hidden = tab_pane(&app, child, 1);
    let push = |app: &App, secs| {
        app.registry.windows[&child].panes[&hidden].command_events.lock().push(PaneCommandEvent {
            event: CommandEvent::CmdEnd(Some(0)),
            at: Instant::now(),
            duration: Some(Duration::from_secs(secs)),
        });
    };
    push(&app, 5);
    app.command_maintenance(child, Instant::now());
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "under min_secs");
    push(&app, 12);
    app.command_maintenance(child, Instant::now());
    assert_eq!(app.registry.windows[&child].tabs.tabs()[1].marks.finished_secs, Some(12));
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    push(&app, 30);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.acknowledge_tab_activations();
    app.command_maintenance(child, Instant::now());
    assert!(
        !app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(),
        "seen during the visit"
    );
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    push(&app, 30);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.acknowledge_tab_activations();
    app.command_maintenance(child, Instant::now());
    assert_eq!(
        app.registry.windows[&child].tabs.tabs()[1].marks.finished_secs,
        Some(30),
        "an unfocused window's visit is no visit"
    );
}

/// The alerts click activates the next marked tab after the active one.
#[test]
fn alerts_click_goes_to_the_next_marked_tab() {
    let (mut app, _main, child) = alerting_owners();
    app.registry.windows.get_mut(&child).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.activate_next_alert(child);
    assert_eq!(app.registry.windows[&child].tabs.active_index(), 1);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked());
}

/// `owners()` with `[notifications] tab_marks` set to `tab_marks` and the status line hidden, after
/// one status sync has applied it.
fn owners_with_tab_marks(tab_marks: bool) -> (App, WindowId, WindowId) {
    owners_with_config(&format!("[notifications]\ntab_marks = {tab_marks}\n"))
}

/// `owners()` with `text` as its config file, after one status sync has applied it.
fn owners_with_config(text: &str) -> (App, WindowId, WindowId) {
    let (mut app, main, child) = owners();
    // Each call writes its own directory, so tests running at once never read another's file.
    let dir = tempfile::tempdir().expect("scratch config directory");
    let path = dir.path().join("sonicterm.toml");
    std::fs::write(&path, text).unwrap();
    app.config = sonicterm_cfg::config::Config::load_strict(&path).expect("test config parses");
    let _ = app.sync_status_line(Instant::now());
    (app, main, child)
}

/// The child window's alert settings after the last sync.
fn child_alerts(app: &App, child: WindowId) -> Option<sonicterm_cfg::status_line::AlertsSettings> {
    app.registry.windows[&child].alert_settings
}

/// With `tab_marks` on, the default, a bell in a hidden tab marks it while no strip shows, the
/// active tab is never marked, and visiting the marked tab clears it.
#[test]
fn tab_marks_mark_a_hidden_tab_without_the_status_line() {
    let (mut app, _main, child) = owners_with_tab_marks(true);
    let (active, hidden) = (tab_pane(&app, child, 0), tab_pane(&app, child, 1));
    worker_batch(&app, child, hidden, b"\x07");
    service(&mut app, child, hidden);
    assert!(app.registry.windows[&child].tabs.tabs()[1].marks.bell, "hidden tab marked");

    worker_batch(&app, child, active, b"\x07");
    service(&mut app, child, active);
    assert!(!app.registry.windows[&child].tabs.tabs()[0].marks.is_marked(), "active tab");

    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "visited");
}

/// With `tab_marks` off and no strip listing `alerts`, a bell in a hidden tab marks nothing.
#[test]
fn tab_marks_off_keeps_marks_behind_the_status_line() {
    let (mut app, _main, child) = owners_with_tab_marks(false);
    let hidden = tab_pane(&app, child, 1);
    worker_batch(&app, child, hidden, b"\x07");
    service(&mut app, child, hidden);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked());
}

/// A reload that turns `tab_marks` off stops marking at the next sync, and one that turns it back
/// on resumes, while the strip stays hidden.
#[test]
fn a_reload_of_tab_marks_applies_at_the_next_sync() {
    let (mut app, _main, child) = owners_with_tab_marks(true);
    assert!(app.registry.windows[&child].alert_settings.is_some());
    app.config.notifications.tab_marks = false;
    let _ = app.sync_status_line(Instant::now());
    assert!(app.registry.windows[&child].alert_settings.is_none(), "off after the reload");
    app.config.notifications.tab_marks = true;
    let _ = app.sync_status_line(Instant::now());
    assert!(app.registry.windows[&child].alert_settings.is_some(), "on again");
}

/// `tab_marks` uses the alerts segment's configured `sources` and `min_secs` while the strip is
/// hidden: a source left out marks nothing, and the threshold is the configured one.
#[test]
fn tab_marks_follow_the_alerts_sources_and_min_secs() {
    let (mut app, _main, child) = owners_with_config(
        "[status_line.segment.alerts]\nsources = [\"notify\", \"finished\"]\nmin_secs = 30\n",
    );
    let settings = child_alerts(&app, child).expect("tab_marks is on by default");
    assert_eq!((settings.bell, settings.notify, settings.finished), (false, true, true));
    assert_eq!(settings.min_secs, 30);
    let hidden = tab_pane(&app, child, 1);
    worker_batch(&app, child, hidden, b"\x07");
    service(&mut app, child, hidden);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "bell left out");
}

/// A shown strip that does not list `alerts` still marks with `tab_marks` on (the full pass), and
/// with `tab_marks` off only a shown strip that lists `alerts` marks; hiding it stops marking.
#[test]
fn the_full_pass_honours_tab_marks_and_the_listed_segment() {
    let (app, _main, child) =
        owners_with_config("[status_line]\nenabled = true\nright = [\"mem\"]\n");
    assert!(child_alerts(&app, child).is_some(), "tab_marks marks beside a strip without alerts");

    let (app, _main, child) = owners_with_config(
        "[notifications]\ntab_marks = false\n[status_line]\nenabled = true\nright = [\"mem\"]\n",
    );
    assert!(child_alerts(&app, child).is_none(), "a strip without alerts marks nothing");

    let (mut app, _main, child) = owners_with_config(
        "[notifications]\ntab_marks = false\n[status_line]\nenabled = true\nright = [\"alerts\"]\n",
    );
    assert!(child_alerts(&app, child).is_some(), "a shown strip listing alerts marks");
    app.toggle_status_line();
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_none(), "hiding the strip stops marking");
}

/// With `tab_marks` off and the strip hidden, an announcing reader in the window turns marks on,
/// and its leaving turns them off again at the next sync.
#[test]
fn a_reader_marks_with_tab_marks_off_until_it_leaves() {
    let (mut app, _main, child) = owners_with_tab_marks(false);
    assert!(child_alerts(&app, child).is_none());
    let mut reader = crate::app::accessibility::WindowAccessibility::default();
    reader.active = true;
    app.accessibility.insert(child, reader);
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_some(), "the reader announces alerts by default");
    app.accessibility.clear();
    let _ = app.sync_status_line(Instant::now());
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_none(), "the reader left");
}

/// A hidden, unheard sync gives the windows their settings once and then leaves them alone until
/// the settings change: a window's value set by hand survives an unchanged sync.
#[test]
fn a_settled_hidden_sync_rewrites_windows_only_on_a_change() {
    let (mut app, _main, child) = owners_with_tab_marks(true);
    app.registry.windows.get_mut(&child).unwrap().alert_settings = None;
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_none(), "no change, so the windows are not walked");
    app.config.notifications.tab_marks = false;
    let _ = app.sync_status_line(Instant::now());
    app.config.notifications.tab_marks = true;
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_some(), "a change walks the windows");
}

/// Every path that builds a terminal window (New Window, tear-out and the first window at resume)
/// gives it the `tab_marks` alert settings, so a bell before the first sync still marks its tab.
#[test]
fn every_terminal_window_constructor_takes_the_tab_marks_settings() {
    for (name, source) in [
        ("misc_window_create.rs", include_str!("misc_window_create.rs")),
        ("tear_out.rs", include_str!("tear_out.rs")),
        ("event_loop.rs", include_str!("event_loop.rs")),
    ] {
        assert_eq!(
            source.matches("alert_settings: self.tab_marks_alert_settings(),").count(),
            1,
            "{name}"
        );
        assert!(!source.contains("alert_settings: None,"), "{name}");
    }
}

/// While the strip stays hidden, a reload that changes only the alerts segment's `sources` or
/// `min_secs` reaches the windows at the next sync, after the hidden path has recorded its settings.
#[test]
fn a_hidden_reload_of_the_alerts_sources_reaches_the_windows() {
    let (mut app, _main, child) = owners_with_tab_marks(true);
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_some_and(|settings| settings.bell));
    let (reloaded, _main, _child) = owners_with_config(
        "[status_line.segment.alerts]\nsources = [\"finished\"]\nmin_secs = 45\n",
    );
    app.config = reloaded.config.clone();
    let _ = app.sync_status_line(Instant::now());
    let settings = child_alerts(&app, child).expect("tab_marks stays on");
    assert_eq!(
        (settings.bell, settings.notify, settings.finished, settings.min_secs),
        (false, false, true, 45)
    );
}

/// A terminal window created after a reload but before the next hidden sync takes the current
/// settings, and the next sync still walks every window, so none keeps settings the reload left.
#[test]
fn a_window_created_between_a_reload_and_its_sync_is_not_skipped() {
    let (mut app, _main, child) = owners_with_tab_marks(true);
    let _ = app.sync_status_line(Instant::now());
    app.config.notifications.tab_marks = false;
    // Stand in for a constructor: it reads the current config before the next sync runs.
    let created = app.tab_marks_alert_settings();
    assert!(created.is_none());
    app.registry.windows.get_mut(&child).unwrap().alert_settings = created;
    app.config.notifications.tab_marks = true;
    let _ = app.sync_status_line(Instant::now());
    assert!(child_alerts(&app, child).is_some(), "the sync after a new window walks every window");
}
