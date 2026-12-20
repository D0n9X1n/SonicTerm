//! The interval between redraw admission and lending a committed synchronized projection.

use super::*;
use crate::app::{
    frame_counters::{DispatchScope, DispatchTotals},
    pane_publication::PaneView,
    redraw::{
        redraw_dispatch_tests::{at_ms, counters_of, paced_owners, set_fake_now},
        DueCause,
    },
    spawn_pane::pack_sync_deadline,
    visible_frame::DisplayFrame,
};
use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
use sonicterm_render_model::{AckReceipt, AckRows, SnapshotSource};
use sonicterm_ui::pane::Rect;
use std::sync::{atomic::Ordering, Arc};
use std::time::Duration;

// Align fake instants to the packed microsecond origin, well past startup pacing.
fn owner_fixture(child: bool) -> (App, WindowId, u64, Instant) {
    let now = crate::app::sync_clock::origin() + Duration::from_secs(3600);
    let previous = now - Duration::from_secs(1);
    let (mut app, main, peer) = paced_owners(previous);
    let owner = if child { peer } else { main };
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    window.redraw.last_present = Some(previous);
    window.mark_redraw(RedrawCause::Expose);
    assert!(!window.sync_frame_forced());
    let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
    set_fake_now(now);
    (app, owner, pane_id, now)
}

// The local producer refuses open updates. Use the worker endpoint and take its exact
// slot directly to exercise the final recheck independently of the UI adoption gate.
fn commit(
    app: &mut App,
    owner: WindowId,
    pane_id: u64,
    bytes: &[u8],
    now: Instant,
) -> DisplayFrame {
    app.__test_pane_worker(owner, pane_id).unwrap().batch(bytes, now);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let pane = window.panes.get_mut(&pane_id).unwrap();
    let key = pane.display_key();
    let mut producer = pane.view_producer.try_recv().unwrap();
    let generation = pane.output_generation.load(Ordering::Acquire);
    producer.service_viewport(
        generation,
        |request| {
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut().freeze_view(request.top);
            Some(PaneView {
                facts: parser.display_facts(&grid),
                grid,
                viewport_top_abs: request.top,
                viewport_anchor: request.anchor,
                overlay: None,
                recovery_proof: None,
            })
        },
        || {},
    );
    assert_eq!(pane.take_ready_view(key).unwrap().output_generation, generation);
    pane.return_producer.try_send(producer).unwrap();
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 400.0, 120.0)).unwrap().unwrap();
    assert!(frame
        .entries
        .iter()
        .any(|entry| entry.id == pane_id && entry.view.output_generation == generation));
    frame
}

fn admit(app: &mut App, owner: WindowId, pane_id: u64, now: Instant) -> bool {
    set_fake_now(now);
    let key = app.registry.windows[&owner].panes[&pane_id].display_key();
    app.admit_published_redraw(owner, pane_id, key)
}

fn frame_wake(app: &App, owner: WindowId, now: Instant) -> Option<Instant> {
    let mut wakes = app
        .frame_due_work_at(now)
        .into_iter()
        .filter(|work| work.owner == Some(owner) && work.cause == DueCause::Frame);
    let first = wakes.next().map(|work| work.deadline);
    assert!(wakes.next().is_none());
    first
}

// Successful controls must actually draw the frozen row and discharge only that generation.
fn present(app: &mut App, owner: WindowId, frame: &DisplayFrame, now: Instant) {
    set_fake_now(now);
    let active = &frame.entries[frame.active_pos];
    let mut posts = Vec::new();
    let outcome = app
        .present_projected(
            owner,
            frame,
            &Default::default(),
            &Default::default(),
            |_, source| {
                source.lend(|panes| {
                    let pane = &panes[frame.active_pos];
                    assert_eq!(pane.id, active.id);
                    assert_eq!(pane.grid.row_at_abs(0).unwrap()[0].ch, 'A');
                    FrameOutcome {
                        outcome: PresentOutcome::Presented,
                        receipts: vec![AckReceipt::from_read(
                            frame.active_pos,
                            pane.id,
                            pane.grid,
                            AckRows::All,
                        )],
                    }
                })
            },
            |id, ticket| {
                posts.push((id, ticket));
                true
            },
        )
        .unwrap();
    assert!(matches!(outcome, Some(PresentOutcome::Presented)));
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].0, active.id);
    let window = &app.registry.windows[&owner];
    assert_eq!(window.redraw.last_present, Some(now));
    assert_eq!(window.panes[&active.id].observed_output_generation, active.view.output_generation);
    assert_eq!(
        window.panes[&active.id].presented_sync_resets,
        active.view.payload.facts.synchronized_output().resets
    );
    assert!(!window.redraw.deferred);
    assert_eq!(frame_wake(app, owner, now), None);
}

// Both owners have a second tab. Split only the drawing owner and keep the peer frontmost
// so neither the main window nor the foreground window can stand in for the frame owner.
#[cfg(any(windows, unix))]
fn title_fixture(child: bool) -> (App, WindowId, WindowId, u64, u64, Instant) {
    let (mut app, owner, _, base) = owner_fixture(child);
    app.__test_seed_tab("second main");
    let peer = *app.registry.windows.keys().find(|&&id| id != owner).unwrap();
    app.__test_set_frontmost_window(Some(peer));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.tabs.activate(1);
    window.reconcile_display_views();
    let left = window.tab_states[1].active_pane;
    // The named-window split hook creates a headless pane without a PTY for either role.
    assert!(app.__test_child_split_active_right(owner));
    let window = &app.registry.windows[&owner];
    let right = window.tab_states[1].active_pane;
    assert_ne!(left, right);
    assert!(!window.sync_frame_forced());
    drop(commit(&mut app, owner, left, b"\x1b]1;sibling\x07\x1b]2;other session\x07", base));
    (app, owner, peer, left, right, base)
}

// Capture only label state: a frame can settle unrelated redraw bookkeeping.
#[cfg(any(windows, unix))]
fn title_state(window: &WindowState) -> impl PartialEq + std::fmt::Debug {
    let labels: Vec<_> = window
        .tabs
        .tabs()
        .iter()
        .map(|tab| {
            (
                tab.id,
                tab.title.clone(),
                tab.auto_title.clone(),
                tab.icon_title.clone(),
                tab.custom_title.clone(),
                tab.label_source_pane,
                tab.foreground_privileged,
            )
        })
        .collect();
    (window.tabs.active_index(), window.tabs.activation(), labels)
}

// The renderer must already see the active lease's OSC values. Explicit cached foreground
// samples select directory versus multiplexer title without a process or a config lookup.
#[cfg(any(windows, unix))]
fn check_projected_title(child: bool) {
    use sonicterm_io::proc_info::ForegroundProcess;
    use sonicterm_ui::tab_icons::{set_tab_icon_policy, with_scoped_tab_icons, TabIconPolicy};

    if crate::app::pty_test_support::isolated() {
        return;
    }
    with_scoped_tab_icons(|| {
        let (mut app, owner, peer, left, right, base) = title_fixture(child);
        set_tab_icon_policy(TabIconPolicy::default());
        let other = title_state(&app.registry.windows[&peer]);
        let tabs = &app.registry.windows[&owner].tabs;
        let inactive = tabs.tabs()[0].clone();
        let activation = tabs.activation();
        let tab_id = tabs.active().unwrap().id;
        let totals = Arc::new(DispatchTotals::default());
        // The third frame changes the source only: equal automatic and effective labels
        // do not let a previously focused pane retain authority over the tab's name.
        for (step, active) in [right, right, left].into_iter().enumerate() {
            let now = at_ms(base, step as u64 * 100);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            if step == 1 {
                window.tabs.set_active_custom_title("mine");
            } else if step == 2 {
                let change = window.begin_pane_focus_change(left).unwrap();
                window.finish_pane_focus_change(change);
                assert_eq!(window.tabs.active().unwrap().label_source_pane, Some(right));
            }
            let pane = window.panes.get_mut(&active).unwrap();
            let parser = Arc::clone(&pane.parser);
            let images = Arc::clone(&pane.inline_images);
            let (process, icon, automatic, shown) = if step == 0 {
                ("zsh", "pinned", "#2 \u{e84f} work/project", "#2 \u{e84f} pinned")
            } else {
                ("tmux", "replacement", "#2 \u{ebc8} build;logs", "#2 \u{ebc8} mine")
            };
            pane.fg_proc_cache = Some((
                now,
                Some(ForegroundProcess { name: process.into(), privileged: step != 0 }),
            ));
            let bytes = format!(
                "\x1b]7;file://localhost/work/project\x07\x1b]2;build;logs\x07\x1b]1;  {icon}  \x07"
            );
            let frame = commit(&mut app, owner, active, bytes.as_bytes(), now);
            assert_eq!(frame.tab_index, 1);
            assert_eq!(frame.active_pos, usize::from(active == right));
            let entry = &frame.entries[frame.active_pos];
            assert_eq!(entry.id, active);
            let facts = &entry.view.payload.facts;
            assert_eq!(facts.cwd(), Some("/work/project"));
            assert_eq!(facts.title(), Some("build;logs"));
            assert_eq!(facts.icon_title().map(str::trim), Some(icon));
            assert!(admit(&mut app, owner, active, now));
            let mut busy = parser.lock();
            busy.advance(
                b"\x1b]7;file://localhost/new/path\x07\x1b]2;live session\x07\x1b]1;live label\x07",
            );
            let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
            let outcome = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |app, source| {
                        let writing = images.try_lock().unwrap();
                        assert_eq!(busy.cwd(), Some("/new/path"));
                        assert_eq!(busy.title(), Some("live session"));
                        assert_eq!(busy.icon_title(), Some("live label"));
                        assert!(writing.is_empty());
                        assert_eq!(source.active, active);
                        assert!(source.panes[frame.active_pos].belongs_to(entry));
                        let tabs = &app.registry.windows[&owner].tabs;
                        assert_eq!((tabs.active_index(), tabs.activation()), (1, activation));
                        let tab = tabs.active().unwrap();
                        assert_eq!(tab.id, tab_id);
                        assert_eq!(tab.auto_title, automatic, "child={child} step={step}");
                        assert_eq!(tab.title, shown);
                        assert_eq!(tab.icon_title.as_deref(), Some(icon));
                        assert_eq!(tab.custom_title.as_deref(), (step != 0).then_some("mine"));
                        assert_eq!(tab.label_source_pane, Some(active));
                        assert_eq!(tab.foreground_privileged, step != 0);
                        let first = &tabs.tabs()[0];
                        assert_eq!(first.id, inactive.id);
                        assert_eq!(first.title, inactive.title);
                        assert_eq!(first.auto_title, inactive.auto_title);
                        assert_eq!(first.icon_title, inactive.icon_title);
                        assert_eq!(first.custom_title, inactive.custom_title);
                        assert_eq!(first.label_source_pane, inactive.label_source_pane);
                        assert_eq!(first.foreground_privileged, inactive.foreground_privileged);
                        assert_eq!(title_state(&app.registry.windows[&peer]), other);
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                    },
                    |_, _| panic!("no receipt to clear"),
                )
                .unwrap();
            drop(scope);
            drop(busy);
            assert!(matches!(outcome, Some(PresentOutcome::Presented)));
            assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
            assert_eq!(title_state(&app.registry.windows[&peer]), other);
        }
        let tabs = &mut app.registry.windows.get_mut(&owner).unwrap().tabs;
        tabs.set_active_custom_title("");
        assert_eq!(tabs.active().unwrap().title, "#2 \u{ebc8} replacement");
    });
}

/// Main-window chrome must read the second tab's focused lease before rendering.
#[cfg(any(windows, unix))]
#[test]
fn projected_title_main_uses_active_facts_before_render() {
    check_projected_title(false);
}

/// A child refresh must not write the main window's tab at the same index.
#[cfg(any(windows, unix))]
#[test]
fn projected_title_child_uses_active_facts_before_render() {
    check_projected_title(true);
}

/// A stale sibling invalidates the whole lease. An open synchronized update after admission
/// also holds the whole frame. Neither can replace even the metadata hidden by a custom title.
#[cfg(any(windows, unix))]
#[test]
fn projected_title_stale_and_sync_deferred_frames_preserve_both_windows() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    sonicterm_ui::tab_icons::with_scoped_tab_icons(|| {
        for child in [false, true] {
            for synchronized in [false, true] {
                let (mut app, owner, peer, left, right, base) = title_fixture(child);
                let tabs = &mut app.registry.windows.get_mut(&owner).unwrap().tabs;
                tabs.set_active_titles("#2 prior".into(), Some("prior label".into()), left);
                tabs.set_active_custom_title("mine");
                let before = title_state(&app.registry.windows[&owner]);
                let other = title_state(&app.registry.windows[&peer]);
                assert!(admit(&mut app, owner, right, base));
                let now = at_ms(base, 1);
                let open = if synchronized { "\x1b[?2026h" } else { "" };
                let bytes = format!(
                    "{open}\x1b]7;file://localhost/rejected/path\x07\x1b]2;rejected\x07\x1b]1;hidden\x07"
                );
                let frame = commit(&mut app, owner, right, bytes.as_bytes(), now);
                let entry = &frame.entries[frame.active_pos];
                assert_eq!(entry.id, right);
                assert_eq!(entry.view.payload.facts.icon_title(), Some("hidden"));
                set_fake_now(now);
                let window = &app.registry.windows[&owner];
                if !synchronized {
                    window.panes[&left].display_changed();
                }
                assert_eq!(frame.is_current(window), synchronized);
                assert_eq!(window.projected_sync_defers(&frame, now), synchronized);
                let parser = Arc::clone(&window.panes[&right].parser);
                let images = Arc::clone(&window.panes[&right].inline_images);
                let busy = parser.lock();
                let writing = images.lock();
                let outcome = app
                    .present_projected(
                        owner,
                        &frame,
                        &Default::default(),
                        &Default::default(),
                        |_, _| panic!("rejected title reached the renderer"),
                        |_, _| panic!("rejected frame posted clearance"),
                    )
                    .unwrap();
                drop((writing, busy));
                assert!(outcome.is_none());
                let window = &app.registry.windows[&owner];
                assert_eq!(window.redraw.deferred_rule == Some(DeferRule::Sync), synchronized);
                assert_eq!(title_state(window), before);
                assert_eq!(title_state(&app.registry.windows[&peer]), other);
            }
        }
    });
}

// Place the same label at row 1, columns 2..7. Only the OSC 8 destination distinguishes views.
#[cfg(any(windows, unix))]
fn hover_link(uri: &str) -> String {
    format!("\x1b[2;3H\x1b]8;;{uri}\x07label\x1b]8;;\x07")
}

// Use the per-window headless hit test for both roles. The right leaf is not the active one,
// and the other window has unrelated feedback that must survive this owner's frame.
#[cfg(any(windows, unix))]
fn hover_fixture(child: bool) -> (App, WindowId, WindowId, u64, u64, Instant) {
    let (mut app, owner, active, base) = owner_fixture(child);
    let peer = *app.registry.windows.keys().find(|&&id| id != owner).unwrap();
    let outer = Rect::new(0.0, 0.0, 400.0, 120.0);
    for id in [owner, peer] {
        assert!(app.__test_set_child_pane_viewport(id, outer, 10.0, 20.0));
    }
    let peer_pane = app.__test_child_active_pane(peer).unwrap();
    let other = app.registry.windows.get_mut(&peer).unwrap();
    other.cursor_pos = (35.0, 30.0);
    other.panes[&peer_pane].parser.lock().advance(hover_link("https://peer.example/").as_bytes());
    app.refresh_target_hover(peer);
    assert_eq!(
        app.registry.windows[&peer].hovered_url.as_ref().unwrap().url,
        "https://peer.example/"
    );

    let pointed = crate::app::next_pane_id();
    let parser = sonicterm_vt::vt::Parser::new_with_staging_pool(
        sonicterm_grid::grid::Grid::new(20, 6),
        None,
        Arc::clone(&app.capture_staging_pool),
    );
    let leaf = PaneState::new_with_media_pool(
        Arc::new(parking_lot::Mutex::new(parser)),
        None,
        &app.inline_media_pool,
    );
    app.__test_set_frontmost_window(Some(owner));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.panes.insert_for_test(pointed, leaf);
    assert!(window.tab_states[0].tree.split(
        active,
        sonicterm_cfg::keymap::Direction::Right,
        pointed
    ));
    window.cursor_pos = (235.0, 30.0);
    window.modifiers = if cfg!(target_os = "macos") {
        winit::keyboard::ModifiersState::SUPER
    } else {
        winit::keyboard::ModifiersState::CONTROL
    };
    let rects = App::compute_pane_rects_for(window);
    assert_eq!(
        crate::app::window_event::headless_pane_cell(&rects, (10.0, 20.0), 235.0, 30.0),
        Some((pointed, 1, 3))
    );
    window.reconcile_display_views();
    drop(commit(&mut app, owner, active, hover_link("https://active.example/").as_bytes(), base));
    (app, owner, peer, active, pointed, base)
}

// Compare feedback and redraw asks together: clearing the peer or reapplying a rejected
// frame must not be hidden by restoring the same URL before the next turn.
#[cfg(any(windows, unix))]
fn hover_feedback(window: &WindowState) -> impl PartialEq + std::fmt::Debug {
    (
        window.hovered_url.clone(),
        window.link_preview.clone(),
        window.hover_link,
        window.hover_unresolved,
        window.hover_detection.is_empty(),
        crate::app::window_state::window_redraw_requests_for(window),
    )
}

// A frozen link must drive chrome before the lend. Keep both live resources unavailable
// through settlement; the isolated child bounds a regression that tries to lock either one.
#[cfg(any(windows, unix))]
fn projected_hover(child: bool) {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, peer, active, pointed, base) = hover_fixture(child);
    let other = hover_feedback(&app.registry.windows[&peer]);
    let pane = &app.registry.windows[&owner].panes[&pointed];
    let parser = Arc::clone(&pane.parser);
    let images = Arc::clone(&pane.inline_images);
    let live = "https://live.example/";
    let initial = app.frame_counters.as_ref().unwrap().hover;
    let totals = Arc::new(DispatchTotals::default());
    let first = "https://first.example/";
    let modifier = app.registry.windows[&owner].modifiers;
    let mut frame = commit(&mut app, owner, pointed, hover_link(first).as_bytes(), base);
    for (step, expected) in
        [Some(first), Some(first), Some("https://next.example/"), None].into_iter().enumerate()
    {
        let now = at_ms(base, step as u64 * 100);
        // Reuse the first lease once with the modifier released: a cache hit must still
        // apply feedback. Later publications replace the same label and then erase it.
        if step >= 2 {
            let bytes = expected.map(hover_link).unwrap_or_else(|| "\x1b[2;1H\x1b[2K".into());
            frame = commit(&mut app, owner, pointed, bytes.as_bytes(), now);
        }
        let modified = step != 1;
        app.registry.windows.get_mut(&owner).unwrap().modifiers =
            if modified { modifier } else { winit::keyboard::ModifiersState::empty() };
        assert_eq!(frame.entries[frame.active_pos].id, active);
        assert_eq!(frame.entries[1].id, pointed);
        assert!(admit(&mut app, owner, active, now));
        let mut busy = parser.lock();
        // RIS removes the frozen destination from the live registry, not just the visible row.
        busy.advance(b"\x1bc");
        busy.advance(hover_link(live).as_bytes());
        let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
        let outcome = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |app, source| {
                    let writing = images.try_lock().unwrap();
                    let window = &app.registry.windows[&owner];
                    let current = busy.grid().row(1)[3].hyperlink().unwrap();
                    assert_eq!(busy.hyperlinks().lookup(current).unwrap().uri.as_ref(), live);
                    assert!(writing.is_empty());
                    assert_eq!(hover_feedback(&app.registry.windows[&peer]), other);
                    assert_eq!(window.cursor_pos, (235.0, 30.0));
                    assert!(!window.hover_unresolved);
                    assert_eq!(
                        window.hovered_url.as_ref().map(|hit| hit.url.as_str()),
                        expected,
                        "child={child} step={step}"
                    );
                    assert_eq!(
                        window.link_preview.as_ref().map(|preview| preview.uri.as_str()),
                        expected.filter(|_| modified)
                    );
                    assert_eq!(window.hover_link, expected.is_some(), "explicit OSC 8 link");
                    if let Some(hit) = &window.hovered_url {
                        assert_eq!(hit.cells.pane_id, pointed);
                        assert_eq!(hit.active(), modified);
                        let span = hit.cells.span_for_row(1).unwrap();
                        assert_eq!((span.start_col, span.end_col), (2, 7));
                        assert_eq!(hit.label.as_ref().unwrap().text, "label");
                    }
                    if let Some(preview) = &window.link_preview {
                        assert!(preview.available);
                        assert_eq!(preview.pointer, (235.0, 30.0));
                    }
                    source.lend(|panes| {
                        let target = &panes[1];
                        assert_eq!(target.id, pointed);
                        assert!(!target.is_active);
                        let link = target.grid.row_at_abs(1).unwrap()[3].hyperlink();
                        let facts = &frame.entries[1].view.payload.facts;
                        assert!(link.is_none_or(|id| busy.hyperlinks().lookup(id).is_none()));
                        assert_eq!(
                            link.map(|id| facts.hyperlink(id).unwrap().uri.as_ref()),
                            expected
                        );
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                    })
                },
                |_, _| panic!("no receipt to clear"),
            )
            .unwrap();
        drop(scope);
        assert!(matches!(outcome, Some(PresentOutcome::Presented)));
        drop(busy);
        assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
        // Click resolution remains live even when the projected cache has a different hit or miss.
        assert_eq!(app.cell_target_at(owner, pointed, 1, 3).unwrap().display, live);
        assert_eq!(hover_feedback(&app.registry.windows[&peer]), other);
    }
    let hover = app.frame_counters.as_ref().unwrap().hover;
    assert_eq!(hover.lookups - initial.lookups, 4);
    assert_eq!(hover.detections - initial.detections, 3);
    assert_eq!(hover.cache_hits - initial.cache_hits, 1);
    assert_eq!(hover.probes_submitted, initial.probes_submitted);
}

/// The main redraw must resolve the stationary pointer from the non-active frozen leaf.
#[cfg(any(windows, unix))]
#[test]
fn projected_hover_main_uses_the_pointed_lease() {
    projected_hover(false);
}

/// The child redraw must use its own lease and leave main-window feedback untouched.
#[cfg(any(windows, unix))]
#[test]
fn projected_hover_child_uses_the_pointed_lease() {
    projected_hover(true);
}

/// Neither a stale layout binding nor an update opened after admission can change hover,
/// submit a probe or populate the cache from a frame that never reaches the renderer.
#[cfg(any(windows, unix))]
#[test]
fn projected_hover_rejected_frames_leave_both_owners_untouched() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for synchronized in [false, true] {
            let (mut app, owner, peer, active, pointed, base) = hover_fixture(child);
            let pane = &app.registry.windows[&owner].panes[&pointed];
            let parser = Arc::clone(&pane.parser);
            let images = Arc::clone(&pane.inline_images);
            parser.lock().advance(hover_link("https://prior.example/").as_bytes());
            app.refresh_target_hover(owner);
            let prior = app.registry.windows[&owner].hovered_url.as_ref().unwrap();
            assert_eq!(prior.cells.pane_id, pointed);
            assert_eq!(prior.url, "https://prior.example/");
            assert!(admit(&mut app, owner, active, base));
            let mut bytes = hover_link("https://rejected.example/");
            if synchronized {
                bytes.insert_str(0, "\x1b[?2026h");
            }
            let now = at_ms(base, 1);
            let frame = commit(&mut app, owner, pointed, bytes.as_bytes(), now);
            set_fake_now(now);
            let window = &app.registry.windows[&owner];
            if !synchronized {
                window.panes[&active].display_changed();
            }
            assert_eq!(frame.is_current(window), synchronized);
            assert_eq!(window.projected_sync_defers(&frame, now), synchronized);
            let before = hover_feedback(window);
            let other = hover_feedback(&app.registry.windows[&peer]);
            let counters = app.frame_counters.as_ref().unwrap().hover;
            let busy = parser.lock();
            let writing = images.lock();
            let outcome = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |_, _| panic!("rejected frame rendered"),
                    |_, _| panic!("rejected frame posted clearance"),
                )
                .unwrap();
            drop((writing, busy));
            assert!(outcome.is_none());
            let window = &app.registry.windows[&owner];
            assert_eq!(window.redraw.deferred_rule == Some(DeferRule::Sync), synchronized);
            assert_eq!(hover_feedback(window), before);
            assert_eq!(hover_feedback(&app.registry.windows[&peer]), other);
            assert_eq!(app.frame_counters.as_ref().unwrap().hover, counters);
        }
    }
}

// An open update arriving after admission must stop the callback before the projected
// snapshot arms a badge. A torn deadline tag must wait for the cap, not the wrong deadline.
#[test]
fn projected_sync_holds_before_snapshot_and_releases_at_deadline_or_cap() {
    use sonicterm_ui::tabs::CommandStatus;
    for child in [false, true] {
        for torn_tag in [false, true] {
            let (mut app, owner, pane_id, base) = owner_fixture(child);
            app.tab_bar_visible = true;
            // Give the active leaf a real, unspent reset. The other visible leaf can
            // still hold the whole frame, including that provisional credit.
            let sibling = crate::app::next_pane_id();
            let parser = sonicterm_vt::vt::Parser::new(sonicterm_grid::grid::Grid::new(80, 24));
            let leaf = PaneState::new(Arc::new(parking_lot::Mutex::new(parser)), None);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.panes.insert_for_test(sibling, leaf);
            assert!(window.tab_states[0].tree.split(
                pane_id,
                sonicterm_cfg::keymap::Direction::Right,
                sibling
            ));
            window.reconcile_display_views();
            window.tabs.set_command_status(
                0,
                CommandStatus::Done { exit: Some(0), until: at_ms(base, 500) },
            );
            drop(commit(&mut app, owner, pane_id, b"\x1b[?2026hA\x1b[?2026l", base));
            assert!(admit(&mut app, owner, pane_id, base));
            let frame = commit(&mut app, owner, sibling, b"\x1b[?2026hB", at_ms(base, 1));
            assert_eq!(frame.entries[frame.active_pos].id, pane_id);
            assert_eq!(frame.entries[1].id, sibling);
            let state = frame.entries[1].view.payload.facts.synchronized_output();
            assert_eq!(state, SyncState { set: true, epoch: 1, resets: 0 });
            let recheck = at_ms(base, 10);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = &window.panes[&sibling];
            let deadline = at_ms(base, 151);
            assert_eq!(
                read_published_sync(&pane.sync_word, &pane.sync_deadline_word).deadline,
                Some(deadline)
            );
            let wake = if torn_tag {
                // The deadline store of the next epoch can precede its word store.
                pane.sync_deadline_word
                    .store(pack_sync_deadline(2, at_ms(base, 200)), Ordering::Relaxed);
                assert_eq!(
                    read_published_sync(&pane.sync_word, &pane.sync_deadline_word).deadline,
                    None
                );
                at_ms(recheck, 150)
            } else {
                deadline
            };
            let parser = Arc::clone(&pane.parser);
            let images = Arc::clone(&pane.inline_images);
            let busy = parser.lock();
            let writing = images.lock();
            let dirty = busy.grid().dirty_rows().collect::<Vec<_>>();
            assert!(dirty.contains(&0));
            let retry = Some(at_ms(base, 40));
            window.retry_not_before = retry;
            let clocks = (window.last_render, window.stream_clock, window.redraw.last_present);
            let causes = window.redraw.snapshot();
            assert_eq!(window.redraw.attempt_sync_resets, [(pane_id, 1), (sibling, 0)]);
            let due = app.redraw_due.len();
            set_fake_now(recheck);
            let totals = Arc::new(DispatchTotals::default());
            let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
            let result = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |_, _| panic!("held projection reached renderer"),
                    |_, _| panic!("held projection posted clearance"),
                )
                .unwrap();
            drop(scope);
            assert!(result.is_none());
            assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
            assert_eq!(app.redraw_due.len(), due, "no badge snapshot");
            let window = &app.registry.windows[&owner];
            assert_eq!(
                (window.last_render, window.stream_clock, window.redraw.last_present),
                clocks
            );
            assert_eq!(window.retry_not_before, retry);
            assert_eq!(window.redraw.snapshot(), causes);
            assert!(window.redraw.cause_pending(RedrawCause::Expose));
            assert!(
                window.redraw.attempt_causes.is_none() && window.redraw.attempt_started.is_none()
            );
            assert!(window.redraw.attempt_sync_resets.is_empty());
            assert!(window.redraw.deferred && !window.redraw.request_in_flight);
            assert_eq!(window.redraw.deferred_rule, Some(DeferRule::Sync));
            assert_eq!(window.redraw.sync_stretch_start, Some(recheck));
            assert!(!window.link_eligible(false));
            assert_eq!(app.pending_redraw_windows.contains(&owner), child);
            assert_eq!(app.pending_redraw, !child);
            assert_eq!(counters_of(&app, owner).defer_sync, 1);
            for id in [pane_id, sibling] {
                let pane = &window.panes[&id];
                assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
                assert!(!pane.publication.has_pending_clearance());
            }
            assert_eq!(busy.grid().dirty_rows().collect::<Vec<_>>(), dirty);
            assert_eq!(frame_wake(&app, owner, recheck), Some(wake));
            window.panes[&sibling].change_signal.reader_released(|_| panic!("no capture retry"));
            let early = wake - Duration::from_nanos(1);
            assert!(!admit(&mut app, owner, pane_id, early));
            assert_eq!(counters_of(&app, owner).defer_sync, 2);
            assert_eq!(frame_wake(&app, owner, early), Some(wake));
            assert!(admit(&mut app, owner, pane_id, wake));
            // Sync held before any image probe. At release only the parser stays busy during draw.
            drop(writing);
            present(&mut app, owner, &frame, wake);
            let window = &app.registry.windows[&owner];
            assert_eq!(window.redraw.sync_stretch_start, None);
            assert_eq!(window.panes[&pane_id].presented_sync_resets, 1);
            assert_eq!(window.panes[&sibling].observed_output_generation, 0);
            drop(busy);
        }
    }
}

// A later reset and reopen leaves the timed-out commit current but gives the worker a
// different deadline. Holding that old epoch would rearm a wake at now on every retry.
#[test]
fn projected_sync_newer_epoch_cannot_rehold_a_released_commit_or_spin() {
    for child in [false, true] {
        let (mut app, owner, pane_id, base) = owner_fixture(child);
        let frame = commit(&mut app, owner, pane_id, b"\x1b[?2026hA", base);
        let at = at_ms(base, 150);
        assert!(admit(&mut app, owner, pane_id, at));
        let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
        worker.batch(b"\x1b[?2026l\x1b[?2026hB", at_ms(at, 1));
        let pane = &app.registry.windows[&owner].panes[&pane_id];
        let live = read_published_sync(&pane.sync_word, &pane.sync_deadline_word);
        assert_eq!((live.set, live.epoch, live.resets), (true, 2, 1));
        assert_eq!(live.deadline, Some(at_ms(at, 151)));
        assert_eq!(
            frame.entries[0].view.payload.facts.synchronized_output(),
            SyncState { set: true, epoch: 1, resets: 0 }
        );
        let recheck = at_ms(at, 2);
        assert_eq!(pane.sync_hold_until(recheck), None);
        present(&mut app, owner, &frame, recheck);
        assert_eq!(counters_of(&app, owner).defer_sync, 0);
        assert!(app.registry.windows[&owner].visible_output_advanced());
        assert_eq!(frame_wake(&app, owner, at_ms(recheck, 1)), None);
    }
}

// An open live update must not suppress a complete frozen view admitted before the write.
#[test]
fn projected_sync_closed_commit_is_safe_when_the_worker_opens_after_admission() {
    for child in [false, true] {
        let (mut app, owner, pane_id, base) = owner_fixture(child);
        let frame = commit(&mut app, owner, pane_id, b"A", base);
        assert!(!frame.entries[0].view.payload.facts.synchronized_output().set);
        assert!(admit(&mut app, owner, pane_id, base));
        app.__test_pane_worker(owner, pane_id).unwrap().batch(b"\x1b[?2026hB", at_ms(base, 1));
        let now = at_ms(base, 2);
        assert!(app.registry.windows[&owner].sync_defers(now));
        present(&mut app, owner, &frame, now);
        assert_eq!(counters_of(&app, owner).defer_sync, 0);
        assert!(app.registry.windows[&owner].visible_output_advanced());
    }
}

// A reset and reopen in one batch grants exactly one successful release. Atlas retry
// preserves that credit; the matching open epoch must hold again after presentation.
#[test]
fn projected_sync_unspent_reset_survives_retry_and_is_spent_once() {
    for child in [false, true] {
        let (mut app, owner, pane_id, base) = owner_fixture(child);
        let frame = commit(&mut app, owner, pane_id, b"\x1b[?2026hA\x1b[?2026l\x1b[?2026h", base);
        let state = frame.entries[0].view.payload.facts.synchronized_output();
        assert_eq!(state, SyncState { set: true, epoch: 2, resets: 1 });
        assert!(admit(&mut app, owner, pane_id, base));
        let outcome = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |_, _| FrameOutcome { outcome: PresentOutcome::AtlasRetry, receipts: Vec::new() },
                |_, _| panic!("a retry posts no clearance"),
            )
            .unwrap();
        assert!(matches!(outcome, Some(PresentOutcome::AtlasRetry)));
        let pane = &app.registry.windows[&owner].panes[&pane_id];
        assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
        let retry = at_ms(base, 40);
        assert!(admit(&mut app, owner, pane_id, retry));
        present(&mut app, owner, &frame, retry);
        app.mark_window_redraw(owner, RedrawCause::Expose);
        assert!(!admit(&mut app, owner, pane_id, at_ms(base, 80)));
        assert_eq!(counters_of(&app, owner).defer_sync, 1);
        assert_eq!(frame_wake(&app, owner, at_ms(base, 80)), Some(at_ms(base, 150)));
    }
}

// Each must-run condition overrides an otherwise matching open hold at both gates.
#[test]
fn projected_sync_forced_frames_reach_the_callback_before_the_deadline() {
    for child in [false, true] {
        for reason in [
            ForcedCause::First,
            ForcedCause::Visibility,
            ForcedCause::Device,
            ForcedCause::Resize,
            ForcedCause::Surface,
        ] {
            let (mut app, owner, pane_id, base) = owner_fixture(child);
            let frame = commit(&mut app, owner, pane_id, b"\x1b[?2026hA", base);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            assert!(window.sync_defers(base));
            match reason {
                ForcedCause::First => window.redraw.last_present = None,
                ForcedCause::Visibility => window.mark_redraw(RedrawCause::Visibility),
                ForcedCause::Device => window.mark_redraw(RedrawCause::DeviceRecovered),
                ForcedCause::Resize => window.redraw.resize_pending = true,
                ForcedCause::Surface => window.redraw.surface_recovery_pending = true,
            }
            assert_eq!(window.sync_forced_cause(), Some(reason));
            assert!(admit(&mut app, owner, pane_id, base));
            present(&mut app, owner, &frame, at_ms(base, 1));
            assert_eq!(counters_of(&app, owner).defer_sync, 0);
            assert_eq!(app.registry.windows[&owner].sync_forced_cause(), None);
        }
    }
}

// Visibility has already presented this open view. A plain close keeps its epoch and
// deadline but releases the hold; reblitting cannot acknowledge the worker's new reset.
#[test]
fn projected_sync_plain_close_releases_the_same_epoch_without_spending_the_reset() {
    for child in [false, true] {
        let (mut app, owner, pane_id, base) = owner_fixture(child);
        let frame = commit(&mut app, owner, pane_id, b"\x1b[?2026hA", base);
        let frozen = frame.entries[0].view.payload.facts.synchronized_output();
        assert_eq!(frozen, SyncState { set: true, epoch: 1, resets: 0 });
        assert!(app.registry.windows[&owner].sync_defers(base));
        app.mark_window_redraw(owner, RedrawCause::Visibility);
        assert!(admit(&mut app, owner, pane_id, base));
        present(&mut app, owner, &frame, at_ms(base, 1));

        let closed = at_ms(base, 40);
        app.__test_pane_worker(owner, pane_id).unwrap().batch(b"\x1b[?2026l", closed);
        let window = &app.registry.windows[&owner];
        assert!(frame.is_current(window) && !window.sync_frame_forced());
        let pane = &window.panes[&pane_id];
        let live = read_published_sync(&pane.sync_word, &pane.sync_deadline_word);
        assert_eq!((live.set, live.epoch, live.resets), (false, frozen.epoch, 1));
        assert_eq!(live.deadline, Some(at_ms(base, 150)));
        app.mark_window_redraw(owner, RedrawCause::Expose);
        assert!(admit(&mut app, owner, pane_id, closed));
        assert_eq!(app.registry.windows[&owner].redraw.attempt_sync_resets, [(pane_id, 1)]);
        let recheck = at_ms(closed, 1);
        set_fake_now(recheck);
        let result = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |_, source| {
                    source.lend(|panes| {
                        assert_eq!(panes[0].id, pane_id);
                        assert!(panes[0].dirty_live_rows().is_empty());
                        FrameOutcome { outcome: PresentOutcome::CachedReblit, receipts: Vec::new() }
                    })
                },
                |_, _| panic!("a cached frame posts no clearance"),
            )
            .unwrap();
        assert!(matches!(result, Some(PresentOutcome::CachedReblit)));
        let window = &app.registry.windows[&owner];
        assert_eq!(window.redraw.last_present, Some(recheck));
        assert_eq!(window.panes[&pane_id].presented_sync_resets, 0);
        assert!(window.visible_output_advanced());
        assert_eq!(counters_of(&app, owner).defer_sync, 0);
        assert_eq!(frame_wake(&app, owner, recheck), None);
    }
}
