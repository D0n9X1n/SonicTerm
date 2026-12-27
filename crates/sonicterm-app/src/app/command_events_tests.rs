use super::*;
use crate::app::output_event::OutputEvent;

thread_local! {
    pub(super) static QUEUE_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The desktop constructor owns all command writers. These headless panes exercise
/// the production batch, flush and owner dispatch without starting native processes.
fn desktop_tabs(count: usize) -> (App, WindowId, Vec<u64>) {
    let mut app =
        crate::shell::LinuxShell::new(Theme::default(), Config::default(), Keymap::default())
            .into_app_for_test();
    let panes = (0..count).map(|_| app.__test_seed_tab("shell")).collect::<Vec<_>>();
    let main = app.registry.main_window_id.unwrap();
    // Test seeders do not spawn workers. Install the same signals as both native spawn paths.
    for pane in &panes {
        let signal = app.command_signal().expect("desktop tracks workers");
        app.main_mut().unwrap().panes.get_mut(pane).unwrap().command_pending = Some(signal);
    }
    (app, main, panes)
}

#[test]
fn ordinary_output_skips_command_queue_locks_and_chrome_allocations() {
    // Count locks through the entire output event, and isolate maintenance allocations
    // from parsing, frame requests and other per-dispatch work.
    let mut readings = Vec::new();
    for count in [1, 4, 100] {
        let (mut app, main, panes) = desktop_tabs(count);
        let pane_id = *panes.last().unwrap();
        let now = Instant::now();
        assert_eq!(app.__test_publish_pane_output(main, pane_id, b"stream"), [main]);
        QUEUE_LOCKS.set(0);
        app.service_output_event(OutputEvent::Pane { window_id: main, pane_id }, now);
        let service_locks = QUEUE_LOCKS.replace(0);
        let counter = crate::lib_tests::CountAllocations::start();
        let changed = app.command_maintenance(main, now);
        let allocations = counter.count();
        drop(counter);
        assert!(!changed);
        assert!(app.main().unwrap().redraw.request_in_flight);
        readings.push((count, service_locks, QUEUE_LOCKS.get(), allocations));
    }
    assert_eq!(readings, [(1, 0, 0, 0), (4, 0, 0, 0), (100, 0, 0, 0)]);
}

#[test]
fn a_hidden_command_is_drained_once_without_locking_its_quiet_siblings() {
    // Multiple markers and an already outstanding output event still give one drain.
    let (mut app, main, panes) = desktop_tabs(100);
    let hidden = panes[2];
    assert_eq!(app.__test_publish_pane_output(main, hidden, b"\x1b]133;C\x07"), [main]);
    assert!(app.__test_publish_pane_output(main, hidden, b"\x1b]133;D;0\x07").is_empty());
    QUEUE_LOCKS.set(0);
    app.service_output_event(
        OutputEvent::Pane { window_id: main, pane_id: hidden },
        Instant::now(),
    );
    assert!(matches!(
        app.main().unwrap().tabs.tabs()[2].command,
        CommandStatus::Done { exit: Some(0), .. }
    ));
    assert_eq!(QUEUE_LOCKS.replace(0), 1);
    app.poll_command_events_for_all_tabs();
    assert_eq!(QUEUE_LOCKS.get(), 0);
}

#[test]
fn direct_apps_still_drain_public_queue_mutations() {
    // Public clients can mutate the underlying Vec without going through a VT worker.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("shell");
    let at = Instant::now();
    app.main().unwrap().panes[&pane].command_events.lock().events.push(PaneCommandEvent {
        event: CommandEvent::CmdStart,
        at,
        duration: None,
    });
    app.poll_command_events_for_all_tabs();
    assert_eq!(state_of(&app, pane).phase, CommandPhase::Running { started_at: at });
}

#[test]
fn a_quiet_desktop_expires_done_chrome_exactly_once() {
    // Even when no badge glyph remains at the deadline, the frame key changes to Idle.
    let (mut app, main, _) = desktop_tabs(2);
    let until = Instant::now();
    app.main_mut()
        .unwrap()
        .tabs
        .set_command_status(0, CommandStatus::Done { exit: Some(1), until });
    assert!(app.command_maintenance(main, until));
    assert_eq!(app.main().unwrap().tabs.tabs()[0].command, CommandStatus::Idle);
    assert!(!app.command_maintenance(main, until));
}

#[test]
fn both_desktop_spawn_paths_attach_the_signal_before_the_worker_clones_it() {
    // A worker without its pane's signal would strand commands behind the empty check.
    const ATTACH: &str = ".command_pending = self.command_signal();";
    let child = include_str!("child_tabs.rs");
    let before = child.split_once("super::spawn_pane::spawn_pane_workers(").expect("worker").0;
    assert!(before.contains(ATTACH));
    let main = include_str!("spawn_pane.rs");
    assert!(main.split_once("fn start_pane_program(").unwrap().1.contains(ATTACH));
    crate::app::source_scan_support::assert_main_pane_starts_its_worker_last();
}

#[test]
fn pending_markers_follow_a_transferred_tab_and_activation_consumes_them_once() {
    // The source must neither consume a moved command nor forget it for the target.
    let (mut app, main, panes) = desktop_tabs(2);
    let pane_id = panes[0];
    let child = app.__test_seed_child_window(&["target"]);
    app.registry.windows.get_mut(&child).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 500.0), 10.0, 20.0));
    assert_eq!(app.__test_publish_pane_output(main, pane_id, b"\x1b]133;C\x07"), [main]);
    app.transfer_tab(None, 0, Some(child), 1).unwrap();
    app.poll_command_events_for_all_tabs();
    assert!(app.services.commands_may_be_pending());
    app.service_output_event(OutputEvent::Pane { window_id: main, pane_id }, Instant::now());
    assert!(matches!(
        app.registry.windows[&child].panes[&pane_id].command_state.phase,
        CommandPhase::Running { .. }
    ));
    assert!(!app.services.commands_may_be_pending());
    app.__test_publish_pane_output(child, pane_id, b"\x1b]133;D;0\x07");
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.acknowledge_tab_activations();
    assert!(!app.services.commands_may_be_pending());
    assert_eq!(
        app.registry.windows[&child].panes[&pane_id].command_state.phase,
        CommandPhase::Prompt
    );
}

#[test]
fn hidden_split_drains_in_leaf_order_and_overflow_resets_the_retained_tail() {
    // Publish right first. Left's later C must still precede right's D when the tab drains.
    let (mut app, main, panes) = desktop_tabs(3);
    let (left, right) = (panes[0], panes[1]);
    let window = app.main_mut().unwrap();
    let moved = window.tabs.tabs()[1].id;
    window.tabs.close(moved);
    window.tab_states.remove(1);
    assert!(window.tab_states[0].tree.split(left, sonicterm_cfg::keymap::Direction::Right, right));
    app.__test_publish_pane_output(main, right, b"\x1b]133;D;0\x07");
    app.__test_publish_pane_output(main, left, b"\x1b]133;C\x07");
    app.poll_command_events_for_all_tabs();
    assert!(matches!(
        app.main().unwrap().tabs.tabs()[0].command,
        CommandStatus::Done { exit: Some(0), .. }
    ));
    assert!(matches!(state_of(&app, left).phase, CommandPhase::Running { .. }));
    let pane = &app.main().unwrap().panes[&left];
    let marker =
        PaneCommandEvent { event: CommandEvent::PromptEnd, at: Instant::now(), duration: None };
    queue_worker_commands(
        &mut pane.command_events.lock(),
        pane.command_pending.as_deref(),
        vec![marker; MAX_PANE_COMMAND_EVENTS + 1],
        SectionCommands::default(),
    );
    app.poll_command_events_for_all_tabs();
    assert_eq!(state_of(&app, left), PaneCommandState { phase: CommandPhase::Prompt, last: None });
    assert!(!app.services.commands_may_be_pending());
}

#[test]
fn a_late_publication_survives_a_drain_and_is_released_after_retirement() {
    // A second producer turn waits for the drain's mutex, just as a worker can
    // outlive its event-loop pane. Dropping its last handle must release the count.
    let (mut app, main, panes) = desktop_tabs(1);
    let pane_id = panes[0];
    app.__test_publish_pane_output(main, pane_id, b"\x1b]133;C\x07");
    let pane = &app.main().unwrap().panes[&pane_id];
    let queue = Arc::clone(&pane.command_events);
    let signal = Arc::clone(pane.command_pending.as_ref().unwrap());
    let mut held = queue.lock();
    let worker_queue = Arc::clone(&queue);
    let worker_signal = Arc::clone(&signal);
    let worker = std::thread::spawn(move || {
        let event = PaneCommandEvent {
            event: CommandEvent::CmdEnd(Some(0)),
            at: Instant::now(),
            duration: None,
        };
        queue_worker_commands(
            &mut worker_queue.lock(),
            Some(&worker_signal),
            vec![event],
            SectionCommands::default(),
        );
    });
    drop(drain_paired(&mut held));
    signal.clear();
    assert!(!app.services.commands_may_be_pending());
    app.__test_invoke_close_active_pane();
    assert!(app.main().unwrap().panes.is_empty());
    drop(held);
    worker.join().unwrap();
    assert!(app.services.commands_may_be_pending());
    assert_eq!(queue.lock().len(), 1);
    drop(signal);
    assert!(!app.services.commands_may_be_pending());
}

/// Prompt completion remains observational; only execution transitions the tab to Running.
#[test]
fn prompt_end_preserves_idle_and_completed_tab_status() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("shell");
    let at = Instant::now();
    app.__test_push_pane_command_event(pane, CommandEvent::PromptEnd, at, None);
    app.poll_command_events_for_all_tabs();
    assert!(matches!(app.main().unwrap().tab_states[0].command, CommandStatus::Idle));
    app.__test_push_pane_command_event(pane, CommandEvent::CmdStart, at, None);
    app.poll_command_events_for_all_tabs();
    assert!(
        matches!(app.main().unwrap().tab_states[0].command, CommandStatus::Running(started) if started == at)
    );
    app.__test_push_pane_command_event(pane, CommandEvent::CmdEnd(Some(0)), at, None);
    app.__test_push_pane_command_event(pane, CommandEvent::PromptEnd, at, None);
    app.poll_command_events_for_all_tabs();
    assert!(matches!(
        app.main().unwrap().tab_states[0].command,
        CommandStatus::Done { exit: Some(0), .. }
    ));
}

#[test]
fn command_event_queue_retains_only_newest_entries() {
    let mut queue = CommandQueue::default();
    append_bounded_command_events(
        &mut queue,
        (0..MAX_PANE_COMMAND_EVENTS + 10).map(|index| PaneCommandEvent {
            event: CommandEvent::CmdEnd(Some((index % 256) as u8)),
            at: Instant::now(),
            duration: None,
        }),
    );

    assert_eq!(queue.len(), MAX_PANE_COMMAND_EVENTS);
    assert_eq!(queue.first().map(|entry| entry.event), Some(CommandEvent::CmdEnd(Some(10))));
}

/// The queue must hold no more memory than its class records.
///
/// The bound above asserts `len`, which is the figure the cap controls.
/// Memory follows `capacity`, and the two part company here: the append
/// extends first and drains second, and `Vec::drain` lowers the length while
/// keeping the allocation. A batch larger than the cap therefore leaves the
/// queue trimmed to 1024 entries and still holding the peak allocation, for as
/// long as the pane lives.
///
/// One parse batch is one PTY chunk, and `OSC 133;A` is about eight bytes, so
/// a 64 KiB chunk of prompt markers is a realistic burst rather than an
/// adversarial one — the shell emits them, and a `for` loop over many short
/// commands produces exactly this.
#[test]
fn command_event_queue_holds_no_more_memory_than_its_class_records() {
    /// The per-pane figure the coverage table records for `CommandEvents`.
    const CLAIMED_PER_PANE_BYTES: usize = 41 * 1024;

    // A burst from one 64 KiB parse batch of prompt markers.
    const BURST: usize = 8 * 1024;

    let mut queue = CommandQueue::default();
    append_bounded_command_events(
        &mut queue,
        (0..BURST).map(|index| PaneCommandEvent {
            event: CommandEvent::CmdEnd(Some((index % 256) as u8)),
            at: Instant::now(),
            duration: None,
        }),
    );

    // `PaneCommandEvent` holds no pointer to further heap, so the records'
    // bytes are exactly the allocation the capacity describes; the queue's one
    // command text is counted at its largest.
    let text =
        sonicterm_grid::grid::CmdlineText::new("x".repeat(sonicterm_grid::grid::MAX_CMDLINE_BYTES));
    queue.cmdline = text.map(|text| (text, None));
    let slot = queue.cmdline.as_ref().map_or(0, |(text, _)| text.capacity());
    let retained = queue.capacity() * std::mem::size_of::<PaneCommandEvent>() + slot;

    assert_eq!(queue.len(), MAX_PANE_COMMAND_EVENTS, "precondition: the cap still bounds length");
    assert!(
        retained <= CLAIMED_PER_PANE_BYTES,
        "the queue holds {retained} bytes ({} entries of capacity) after a {BURST}-event \
         batch, but the coverage table records {CLAIMED_PER_PANE_BYTES} per pane — the cap \
         bounds length and the memory follows capacity",
        queue.capacity()
    );
}

/// The main window's command state for `pane`.
fn state_of(app: &App, pane: u64) -> PaneCommandState {
    app.main().unwrap().panes[&pane].command_state
}

/// Every transition row: `B` and `A` confirm a prompt, `C` runs from its instant, `D` records the
/// worker's duration, an `A` while running ends the command as abandoned, and `D` without `C`
/// records no duration. No exit code is kept.
#[test]
fn pane_command_state_follows_each_marker() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("shell");
    let start = Instant::now();
    assert_eq!(state_of(&app, pane), PaneCommandState::default(), "no marker: Unknown");
    app.__test_push_pane_command_event(pane, CommandEvent::PromptEnd, start, None);
    app.poll_command_events_for_all_tabs();
    assert_eq!(state_of(&app, pane).phase, CommandPhase::Prompt);
    let run = start + Duration::from_secs(1);
    app.__test_push_pane_command_event(pane, CommandEvent::CmdStart, run, None);
    app.poll_command_events_for_all_tabs();
    assert_eq!(state_of(&app, pane).phase, CommandPhase::Running { started_at: run });
    let end = run + Duration::from_secs(5);
    app.__test_push_pane_command_event(
        pane,
        CommandEvent::CmdEnd(Some(2)),
        end,
        Some(Duration::from_secs(5)),
    );
    app.poll_command_events_for_all_tabs();
    let done =
        LastCommand { ended_at: end, duration: Some(Duration::from_secs(5)), abandoned: false };
    assert_eq!(
        state_of(&app, pane),
        PaneCommandState { phase: CommandPhase::Prompt, last: Some(done) }
    );
    let rerun = end + Duration::from_secs(1);
    let prompt = rerun + Duration::from_secs(3);
    app.__test_push_pane_command_event(pane, CommandEvent::CmdStart, rerun, None);
    app.__test_push_pane_command_event(pane, CommandEvent::PromptStart, prompt, None);
    app.poll_command_events_for_all_tabs();
    let abandoned =
        LastCommand { ended_at: prompt, duration: Some(Duration::from_secs(3)), abandoned: true };
    assert_eq!(
        state_of(&app, pane),
        PaneCommandState { phase: CommandPhase::Prompt, last: Some(abandoned) }
    );
    app.__test_push_pane_command_event(pane, CommandEvent::PromptStart, prompt, None);
    app.__test_push_pane_command_event(pane, CommandEvent::CmdEnd(None), prompt, None);
    app.poll_command_events_for_all_tabs();
    let bare = LastCommand { ended_at: prompt, duration: None, abandoned: false };
    assert_eq!(state_of(&app, pane).last, Some(bare), "D without C has no duration");
}

/// An overflowed queue resets the state before its retained tail, so a tail that starts after a
/// lost `C` never leaves a stale `Running`; the flag clears with the drain.
#[test]
fn overflow_resets_command_state_before_the_tail() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("shell");
    let at = Instant::now();
    app.__test_push_pane_command_event(pane, CommandEvent::CmdStart, at, None);
    app.poll_command_events_for_all_tabs();
    assert!(matches!(state_of(&app, pane).phase, CommandPhase::Running { .. }));
    let burst = (0..=MAX_PANE_COMMAND_EVENTS).map(|_| PaneCommandEvent {
        event: CommandEvent::CmdEnd(None),
        at,
        duration: None,
    });
    {
        let main = app.main().unwrap();
        let mut queue = main.panes[&pane].command_events.lock();
        append_bounded_command_events(&mut queue, burst);
        assert!(queue.overflowed);
    }
    app.poll_command_events_for_all_tabs();
    let state = state_of(&app, pane);
    assert_eq!(state.phase, CommandPhase::Prompt, "the tail's D, applied after the reset");
    assert_eq!(state.last.map(|last| last.duration), Some(None));
    assert!(!app.main().unwrap().panes[&pane].command_events.lock().overflowed);
    {
        let main = app.main().unwrap();
        let mut queue = main.panes[&pane].command_events.lock();
        let tail = (0..=MAX_PANE_COMMAND_EVENTS).map(|_| PaneCommandEvent {
            event: CommandEvent::PromptEnd,
            at,
            duration: None,
        });
        append_bounded_command_events(&mut queue, tail);
    }
    app.poll_command_events_for_all_tabs();
    assert_eq!(state_of(&app, pane), PaneCommandState { phase: CommandPhase::Prompt, last: None });
}

/// A background tab's pane keeps its own state in a torn-out window, and each pane's state is its own.
#[test]
fn background_and_torn_out_panes_keep_their_command_state() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["front", "back"]);
    let panes = app.__test_child_pane_ids(child).unwrap();
    let (front, back) = (panes[0], panes[1]);
    let at = Instant::now();
    for (pane, event) in [(front, CommandEvent::PromptEnd), (back, CommandEvent::CmdStart)] {
        app.registry.windows[&child].panes[&pane].command_events.lock().push(PaneCommandEvent {
            event,
            at,
            duration: None,
        });
    }
    let config = app.config.clone();
    poll_command_events_for_child_window(app.registry.windows.get_mut(&child).unwrap(), &config);
    let window = &app.registry.windows[&child];
    assert_eq!(window.panes[&front].command_state.phase, CommandPhase::Prompt);
    assert_eq!(window.panes[&back].command_state.phase, CommandPhase::Running { started_at: at });
}

/// A pane whose process exited has no confirmed prompt; its last command is kept.
#[test]
fn pane_exit_makes_the_phase_unknown() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("shell");
    let at = Instant::now();
    app.__test_push_pane_command_event(pane, CommandEvent::CmdEnd(None), at, None);
    app.poll_command_events_for_all_tabs();
    assert_eq!(state_of(&app, pane).phase, CommandPhase::Prompt);
    app.handle_pane_process_exited(pane, sonicterm_types::PaneExitStatus::Code(1));
    let state = state_of(&app, pane);
    assert_eq!(state.phase, CommandPhase::Unknown);
    assert!(state.last.is_some());
}

/// A long command notifies on the desktop whenever `long_command` is on, whatever `osc9` says
/// (which governs program notifications only), and never while it is off or the command was short.
#[test]
fn long_command_notifications_follow_only_their_own_setting() {
    use sonicterm_cfg::config::Osc9Delivery;
    let long = Some(Duration::from_secs(120));
    for osc9 in [Osc9Delivery::App, Osc9Delivery::Off, Osc9Delivery::Desktop] {
        let mut config = Config::default();
        config.notifications.long_command = true;
        config.notifications.osc9 = osc9;
        assert_eq!(
            long_command_message(&config, long, Some(0), None).as_deref(),
            Some("Command completed successfully after 120s"),
            "{osc9:?}"
        );
        assert_eq!(
            long_command_message(&config, Some(Duration::from_secs(1)), Some(0), None),
            None
        );
        config.notifications.long_command = false;
        assert_eq!(long_command_message(&config, long, Some(1), None), None);
    }
}

/// A long command's text is shown only with `long_command_cmdline` on (default off); shown, its
/// control and format characters become spaces and it is cut to 120 characters.
#[test]
fn cmdline_not_shown_unless_opted_in() {
    let long = Some(Duration::from_secs(20));
    let text = sonicterm_grid::grid::CmdlineText::new("make\ttest\u{202e}x".to_owned());
    let mut config = Config::default();
    config.notifications.long_command = true;
    assert!(!config.notifications.long_command_cmdline, "the default keeps command text private");
    assert_eq!(
        long_command_message(&config, long, Some(0), text.as_ref()).as_deref(),
        Some("Command completed successfully after 20s")
    );
    config.notifications.long_command_cmdline = true;
    assert_eq!(
        long_command_message(&config, long, Some(2), text.as_ref()).as_deref(),
        Some("Command failed with exit code 2: make test x")
    );
    let wide = sonicterm_grid::grid::CmdlineText::new("y".repeat(300));
    let message = long_command_message(&config, long, None, wide.as_ref()).unwrap();
    assert_eq!(message, format!("Command completed after 20s: {}", "y".repeat(120)));
}

/// Native ids carry the pane and a per-process nonce, so two panes, or two SonicTerm processes,
/// using the same OSC 99 id never replace each other's notifications.
#[test]
fn native_ids_are_distinct_per_pane() {
    let first = crate::app::desktop_notify::native_notice_id(1, "job");
    assert_eq!(first, crate::app::desktop_notify::native_notice_id(1, "job"));
    assert_ne!(first, crate::app::desktop_notify::native_notice_id(2, "job"));
    assert!(first.starts_with("sonicterm-") && first.ends_with("-1-job"), "{first}");
}
