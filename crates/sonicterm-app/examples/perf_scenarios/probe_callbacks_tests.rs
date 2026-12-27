//! S13 input order inside one outer loop turn: `new_events`, then the redraw, then `about_to_wait`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::super::probe_tests::*;
use super::*;

/// One probe running a plan's real typing step, its meter started 10 s before now, and the turn's
/// order as the App and the harness saw it: callbacks by name, typed characters as `input <c>`. One
/// fake clock serves every read the turn's callbacks make; the forward itself still reads the real one.
struct Turn {
    probe: Probe,
    pane: u64,
    log: RefCell<Vec<String>>,
    frames: Rc<Cell<u64>>,
    clock: Rc<Cell<Instant>>,
    phase_started: Instant,
}

/// The `scenario` probe at its plan's typing step, role and meter, its first character due at the
/// phase's start. The start is 10 s back, so a fake injection precedes the real end of a redraw.
fn turn(scenario: &'static str) -> Turn {
    let (mut probe, pane) = typing_probe(scenario, "default");
    let plan = Arc::clone(&probe.plan);
    let (step, phase) = plan
        .steps
        .iter()
        .enumerate()
        .find_map(|(index, step)| match step {
            Step::Phase(phase) if matches!(phase.driver, Driver::Typing { .. }) => {
                Some((index, phase))
            }
            _ => None,
        })
        .expect("a typing phase");
    let Driver::Typing { role, .. } = phase.driver else { unreachable!() };
    probe.role_panes = vec![pane; role + 1];
    probe.stage = Stage::Steps(step);
    let phase_started =
        Instant::now().checked_sub(Duration::from_secs(10)).expect("a clock past 10 s");
    let mut meter = PhaseMeter::start(phase.name, phase.kind, None, false, None, None);
    meter.started = phase_started;
    probe.meter = Some(meter);
    let frames = Rc::new(Cell::new(0));
    probe.test_frames = Some(Rc::clone(&frames));
    if let DriverState::Typing(typing) = &mut probe.driver {
        typing.role = role;
        typing.first_at = Some(phase_started);
    }
    assert_eq!(probe.active_pane(), Some(pane), "the seeded pane is the active pane");
    let clock = Rc::new(Cell::new(phase_started));
    Turn { probe, pane, log: RefCell::default(), frames, clock, phase_started }
}

/// The plan step named `name`: a phase by its name or a checkpoint by its label.
fn step_named(probe: &Probe, name: &str) -> usize {
    probe
        .plan
        .steps
        .iter()
        .position(|step| match step {
            Step::Phase(phase) => phase.name == name,
            Step::Checkpoint(label) => *label == name,
            Step::Act(_) => false,
        })
        .unwrap_or_else(|| panic!("step {name}"))
}

impl Turn {
    /// The instant `offset_ms` after the phase's start.
    fn at_ms(&self, offset_ms: u64) -> Instant {
        self.phase_started + Duration::from_millis(offset_ms)
    }

    /// Set the fake clock every callback of the turn reads.
    fn set(&self, now: Instant) {
        self.clock.set(now);
    }

    /// The order recorded so far.
    fn entries(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    /// Characters typed so far.
    fn typed(&self) -> u32 {
        let DriverState::Typing(typing) = &self.probe.driver else { panic!("a typing driver") };
        typing.typed
    }

    /// `new_events` through the production service, reading the fake clock. Only the commit is replaced,
    /// because the window event needs a real loop; `during` runs inside the App's dispatch.
    fn new_events(&mut self, exiting: bool, during: impl FnOnce(&mut App, &Cell<Instant>)) {
        let Self { probe, log, clock, .. } = self;
        let (log, clock): (&RefCell<Vec<String>>, &Cell<Instant>) = (log, clock);
        probe.new_events_service(
            &(),
            |_loop| exiting,
            || clock.get(),
            |app, _loop| {
                log.borrow_mut().push("new_events".to_owned());
                during(app, clock);
            },
            |probe, active| {
                probe.type_next(
                    active,
                    || clock.get(),
                    |_probe, _loop, character| {
                        log.borrow_mut().push(format!("input {character}"));
                    },
                );
            },
        );
    }

    /// Output the pane's worker publishes outside any dispatch, such as an echo before the redraw.
    fn publish(&mut self, bytes: &[u8]) {
        let main = sonicterm_app::app::synthetic_main_window_id();
        self.probe.app.__test_publish_pane_output(main, self.pane, bytes);
    }

    /// A main-window redraw through the real `forward`; with `presents`, its dispatch advances the frame
    /// count as a presenting frame does. Returns the real clock read just before and just after it.
    fn redraw(&mut self, presents: bool) -> (Instant, Instant) {
        let Self { probe, log, frames, .. } = self;
        let invocation = Invocation::of(InvocationKind::WindowEvent { redraw: true }, None, false);
        let before = Instant::now();
        probe.forward(&(), Dispatch::Redraw, invocation, |_app, _loop| {
            log.borrow_mut().push("redraw".to_owned());
            if presents {
                frames.set(frames.get() + 1);
            }
        });
        (before, Instant::now())
    }

    /// `about_to_wait` at the fake clock: the callback's `maybe_scan`, then `drive`'s due gate and the
    /// typing step `inject_typing` runs. The source test below pins those calls.
    fn about_to_wait(&mut self) {
        let Self { probe, log, clock, .. } = self;
        let now = clock.get();
        log.borrow_mut().push("about_to_wait".to_owned());
        probe.maybe_scan(now, ScanTrigger::Harness);
        if probe.driver_due_by(now) {
            probe.type_next(
                &(),
                || now,
                |_probe, _loop, character| {
                    log.borrow_mut().push(format!("input {character}"));
                },
            );
        }
    }
}

/// Assert the credited latency ends at the redraw forward's own end, inside the real readings around it.
fn assert_credited_by(sample: &LatencySample, injected: Instant, redraw: (Instant, Instant)) {
    assert_eq!(sample.reason, crate::record::CREDITED);
    let latency_ms = sample.latency_ms.expect("a credited latency");
    assert!(latency_ms >= ms_between(injected, redraw.0), "{latency_ms}");
    assert!(latency_ms <= ms_between(injected, redraw.1), "{latency_ms}");
}

/// A character due as the turn starts is typed in `new_events`, before the turn's frame; the real
/// redraw that shows the echo credits it with its own end and the injection's exact phase offset,
/// and the turn's `about_to_wait` types nothing more, however late it runs.
#[test]
fn a_due_s13_character_is_typed_before_the_frame_and_only_once() {
    let mut turn = turn("S13");
    turn.set(turn.at_ms(37));
    turn.new_events(false, |_app, _clock| {});
    turn.publish(b"a");
    let redraw = turn.redraw(true);
    turn.set(turn.at_ms(9_000));
    turn.about_to_wait();
    assert_eq!(turn.entries(), ["new_events", "input a", "redraw", "about_to_wait"]);
    assert_eq!(turn.typed(), 1);
    assert_eq!(turn.probe.samples.len(), 1);
    assert_credited_by(&turn.probe.samples[0], turn.at_ms(37), redraw);
    assert_eq!(turn.probe.samples[0].inject_phase_ms, Some(37.0));
}

/// `new_events` reads its clock after the App's turn: one nanosecond before the deadline types nothing,
/// in either callback; a turn whose App dispatch reaches the exact deadline types the character early.
#[test]
fn early_typing_reads_the_clock_after_the_forward_and_admits_the_exact_deadline() {
    let mut turn = turn("S13");
    let due = turn.at_ms(0);
    turn.set(due - Duration::from_nanos(1));
    turn.new_events(false, |_app, _clock| {});
    turn.about_to_wait();
    assert_eq!(turn.typed(), 0);
    assert!(!turn.probe.s13_turn_spent);
    turn.new_events(false, |_app, clock| clock.set(due));
    assert_eq!(turn.entries(), ["new_events", "about_to_wait", "new_events", "input a"]);
}

/// The run's deadline bounds early typing: a read at the deadline types nothing, one before it types.
#[test]
fn early_typing_stops_at_the_run_deadline() {
    let mut turn = turn("S13");
    let due = turn.at_ms(0);
    turn.set(due);
    turn.probe.run_deadline = due;
    turn.new_events(false, |_app, _clock| {});
    assert_eq!(turn.typed(), 0);
    turn.probe.run_deadline = due + Duration::from_nanos(1);
    turn.new_events(false, |_app, _clock| {});
    assert_eq!(turn.typed(), 1);
}

/// A late loop catches up one character per outer turn, and the next turn types the next character.
#[test]
fn a_late_s13_turn_catches_up_once_and_the_next_turn_types_the_next() {
    let mut turn = turn("S13");
    turn.set(turn.at_ms(5_000));
    turn.new_events(false, |_app, _clock| {});
    turn.publish(b"a");
    turn.redraw(true);
    turn.about_to_wait();
    turn.new_events(false, |_app, _clock| {});
    turn.about_to_wait();
    let expected = [
        "new_events",
        "input a",
        "redraw",
        "about_to_wait",
        "new_events",
        "input b",
        "about_to_wait",
    ];
    assert_eq!(turn.entries(), expected);
}

/// A character that comes due during the turn's redraw is typed by `about_to_wait`, once.
#[test]
fn a_character_due_inside_the_redraw_is_typed_once_by_about_to_wait() {
    let mut turn = turn("S13");
    turn.set(turn.at_ms(0) - Duration::from_nanos(1));
    turn.new_events(false, |_app, _clock| {});
    turn.redraw(false);
    // Both checks run well past the next deadline too; the turn's one character is already spent.
    turn.set(turn.at_ms(5_000));
    turn.about_to_wait();
    turn.about_to_wait();
    let expected = ["new_events", "redraw", "about_to_wait", "input a", "about_to_wait"];
    assert_eq!(turn.entries(), expected);
}

/// A prompt absent through `new_events` and found only by `about_to_wait`'s scan is typed there, once.
/// The clock runs past the forward's real scan, so the throttle lets `about_to_wait` scan again.
#[test]
fn a_prompt_found_only_by_about_to_wait_is_typed_once_there() {
    let mut turn = turn("S13");
    if let DriverState::Typing(typing) = &mut turn.probe.driver {
        typing.origin = None;
        typing.first_at = None;
    }
    turn.new_events(false, |_app, _clock| {});
    assert!(!turn.probe.s13_turn_spent);
    turn.publish(workload::PROMPT.as_bytes());
    turn.set(Instant::now() + Duration::from_secs(1));
    turn.about_to_wait();
    turn.about_to_wait();
    assert_eq!(turn.entries(), ["new_events", "about_to_wait", "input a", "about_to_wait"]);
}

/// A prompt that the `new_events` forward's own scan discovers is not typed into early, and the
/// budget is not spent: the first character comes from `about_to_wait`, once.
#[test]
fn a_prompt_found_by_the_new_events_scan_waits_for_about_to_wait() {
    let mut turn = turn("S13");
    let pane = turn.pane;
    if let DriverState::Typing(typing) = &mut turn.probe.driver {
        typing.origin = None;
        typing.first_at = None;
    }
    turn.new_events(false, |app, _clock| {
        let main = sonicterm_app::app::synthetic_main_window_id();
        app.__test_publish_pane_output(main, pane, workload::PROMPT.as_bytes());
    });
    let DriverState::Typing(typing) = &turn.probe.driver else { unreachable!() };
    assert!(typing.origin.is_some() && typing.first_at.is_some(), "the forward's scan found it");
    assert!(!turn.probe.s13_turn_spent);
    turn.set(Instant::now() + Duration::from_secs(1));
    turn.about_to_wait();
    turn.about_to_wait();
    assert_eq!(turn.entries(), ["new_events", "about_to_wait", "input a", "about_to_wait"]);
}

/// Two turns: the first types `a` early; in the second, `b` is due while `a` is still open, so
/// `new_events` leaves `a` open, the real redraw settles it, and `about_to_wait` types `b` once. A
/// redraw that shows the echo credits `a` with its own end; one that does not leaves `a` to close at
/// `b`'s injection as no-candidate. Both keep `a`'s exact offset from the meter's start.
#[test]
fn an_open_sample_keeps_its_frame_and_the_next_character_waits_for_about_to_wait() {
    for echo in [true, false] {
        let mut turn = turn("S13");
        turn.set(turn.at_ms(5_000));
        turn.new_events(false, |_app, _clock| {});
        turn.about_to_wait();
        assert!(turn.probe.open_sample.is_some(), "a's sample is still open");
        turn.new_events(false, |_app, _clock| {});
        assert!(turn.probe.open_sample.is_some() && turn.probe.samples.is_empty());
        if echo {
            turn.publish(b"a");
        }
        let redraw = turn.redraw(true);
        turn.about_to_wait();
        turn.about_to_wait();
        let expected = [
            "new_events",
            "input a",
            "about_to_wait",
            "new_events",
            "redraw",
            "about_to_wait",
            "input b",
            "about_to_wait",
        ];
        assert_eq!(turn.entries(), expected);
        assert_eq!(turn.probe.samples.len(), 1);
        let sample = &turn.probe.samples[0];
        assert_eq!(sample.inject_phase_ms, Some(5_000.0));
        if echo {
            assert_credited_by(sample, turn.at_ms(5_000), redraw);
        } else {
            assert_eq!(sample.reason, UnattributedReason::NoCandidate.as_str());
        }
    }
}

/// `new_events` types, opens and spends nothing outside a live S13 typing step: not running, past the
/// deadline, exiting, another scenario, no meter, an inactive pane, a driver that does not spread, a
/// stale typing driver under the `tail`, `idle` or `end` step, or a meter or role not the step's own.
#[test]
fn new_events_types_nothing_outside_a_live_s13_typing_phase() {
    fn typing(turn: &mut Turn) -> &mut Typing {
        let DriverState::Typing(typing) = &mut turn.probe.driver else { unreachable!() };
        typing
    }
    let cases: [(&str, &'static str, fn(&mut Turn), bool); 13] = [
        ("startup", "S13", |turn| turn.probe.stage = Stage::Startup, false),
        ("done", "S13", |turn| turn.probe.stage = Stage::Done, false),
        ("expired", "S13", |turn| turn.probe.run_deadline = turn.clock.get(), false),
        ("exiting", "S13", |_turn| {}, true),
        ("other scenario", "S2", |_turn| {}, false),
        ("no running phase", "S13", |turn| turn.probe.meter = None, false),
        ("inactive pane", "S13", |turn| typing(turn).pane = u64::MAX, false),
        ("no spread", "S13", |turn| typing(turn).spread_phase = false, false),
        (
            "tail step",
            "S13",
            |turn| turn.probe.stage = Stage::Steps(step_named(&turn.probe, "tail")),
            false,
        ),
        (
            "idle step",
            "S13",
            |turn| turn.probe.stage = Stage::Steps(step_named(&turn.probe, "idle")),
            false,
        ),
        (
            "checkpoint step",
            "S13",
            |turn| turn.probe.stage = Stage::Steps(step_named(&turn.probe, "end")),
            false,
        ),
        (
            "meter of another phase",
            "S13",
            |turn| {
                if let Some(meter) = turn.probe.meter.as_mut() {
                    meter.name = "tail";
                }
            },
            false,
        ),
        ("another role", "S13", |turn| typing(turn).role = 0, false),
    ];
    for (name, scenario, setup, exiting) in cases {
        let mut turn = turn(scenario);
        turn.set(turn.at_ms(5_000));
        setup(&mut turn);
        turn.new_events(exiting, |_app, _clock| {});
        assert!(!turn.entries().iter().any(|entry| entry.starts_with("input")), "{name}");
        assert_eq!(turn.typed(), 0, "{name}");
        assert!(turn.probe.open_sample.is_none() && !turn.probe.s13_turn_spent, "{name}");
    }
}

/// The App's own turn can move the active pane; `new_events` then types and spends nothing.
#[test]
fn a_pane_change_inside_the_forward_refuses_early_typing() {
    let mut turn = turn("S13");
    turn.set(turn.at_ms(5_000));
    turn.new_events(false, |app, _clock| {
        let main = app.main_mut().expect("the seeded main window");
        let index = main.tabs.active_index();
        main.tab_states[index].active_pane = u64::MAX;
    });
    assert_eq!(turn.entries(), ["new_events"]);
    assert!(turn.typed() == 0 && !turn.probe.s13_turn_spent);
}

/// The production admission after the forward refuses any change to the snapshot it read before:
/// the meter, the step, the role's pane, the prompt origin, the schedule anchor, or a sample opened.
#[test]
fn early_typing_refuses_a_live_change_after_the_forward() {
    let mutations: [(&str, fn(&mut Probe)); 6] = [
        ("meter restarted", |probe| {
            if let Some(meter) = probe.meter.as_mut() {
                meter.started += Duration::from_millis(1);
            }
        }),
        ("step moved", |probe| probe.stage = Stage::Steps(step_named(probe, "tail"))),
        ("role pane moved", |probe| {
            if let Some(pane) = probe.role_panes.last_mut() {
                *pane = u64::MAX;
            }
        }),
        ("origin moved", |probe| {
            if let DriverState::Typing(typing) = &mut probe.driver {
                typing.origin = Some((9, 9));
            }
        }),
        ("anchor moved", |probe| {
            if let DriverState::Typing(typing) = &mut probe.driver {
                typing.first_at = typing.first_at.map(|at| at + Duration::from_millis(1));
            }
        }),
        ("sample opened", |probe| {
            probe.open_typing_sample(Instant::now);
        }),
    ];
    for (name, mutate) in mutations {
        let mut turn = turn("S13");
        let now = turn.at_ms(5_000);
        let ready = turn.probe.s13_ready().expect("a ready typing step");
        assert!(turn.probe.early_typing_admits(ready, now, false), "{name}: admitted unchanged");
        mutate(&mut turn.probe);
        assert!(!turn.probe.early_typing_admits(ready, now, false), "{name}");
    }
    let turn = turn("S13");
    let ready = turn.probe.s13_ready().expect("a ready typing step");
    assert!(!turn.probe.early_typing_admits(ready, turn.at_ms(5_000), true), "exiting");
    assert!(!turn.probe.early_typing_admits(ready, turn.probe.run_deadline, false), "deadline");
}

/// The typing step neither opens nor spends when typing is finished or the prompt is not yet found.
#[test]
fn finished_or_promptless_typing_opens_and_spends_nothing() {
    for finished in [true, false] {
        let mut turn = turn("S13");
        if let DriverState::Typing(typing) = &mut turn.probe.driver {
            if finished {
                typing.typed = typing.chars;
            } else {
                typing.origin = None;
            }
        }
        let typed_now = turn
            .probe
            .type_next(&(), Instant::now, |_probe, _loop, _character| panic!("nothing to commit"));
        assert!(!typed_now, "finished: {finished}");
        assert!(!turn.probe.s13_turn_spent && turn.probe.samples.is_empty());
        assert!(turn.probe.open_sample.is_none());
    }
}

/// A turn spent before its phase ends does not outlive it: with the driver and meter gone, as a phase
/// end leaves them, nothing is due and the next `new_events` clears the budget and types nothing.
#[test]
fn a_spent_turn_does_not_leak_past_its_phase() {
    let mut turn = turn("S13");
    turn.set(turn.at_ms(5_000));
    turn.new_events(false, |_app, _clock| {});
    assert!(turn.probe.s13_turn_spent);
    turn.probe.close_sample(UnattributedReason::NoCandidate);
    turn.probe.driver = DriverState::None;
    turn.probe.meter = None;
    turn.probe.stage = Stage::Steps(step_named(&turn.probe, "tail"));
    assert!(!turn.probe.driver_due_by(turn.clock.get()));
    turn.new_events(false, |_app, _clock| {});
    assert!(!turn.probe.s13_turn_spent);
    assert_eq!(turn.entries(), ["new_events", "input a", "new_events"]);
}

/// A spent S13 turn refuses the typing step without opening or closing a sample.
#[test]
fn a_spent_s13_turn_refuses_typing_without_touching_samples() {
    let mut turn = turn("S13");
    turn.probe.s13_turn_spent = true;
    let typed_now = turn.probe.type_next(&(), Instant::now, |_probe, _loop, _character| {
        panic!("a spent turn commits nothing")
    });
    assert!(!typed_now);
    assert_eq!(turn.typed(), 0);
    assert!(turn.probe.open_sample.is_none() && turn.probe.samples.is_empty());
}

/// Other typing has no per-turn budget: each `about_to_wait` pass catches up one character.
#[test]
fn other_typing_keeps_one_character_per_pass_without_a_turn_budget() {
    let mut turn = turn("S2");
    turn.set(turn.at_ms(5_000));
    turn.new_events(false, |_app, _clock| {});
    turn.about_to_wait();
    turn.about_to_wait();
    let expected = ["new_events", "about_to_wait", "input a", "about_to_wait", "input b"];
    assert_eq!(turn.entries(), expected);
    assert!(!turn.probe.s13_turn_spent);
}

/// The production callbacks reach the bodies these tests drive: `new_events` runs the service with the
/// loop's `exiting`, the real clock and `inject_typing`, and reads that clock only after its forward for
/// the admission; `about_to_wait` scans, then advances to `drive`, which gates on `driver_due_by`; and
/// `inject_typing` types through `type_next`. The headless stand-ins above copy no admission or due logic.
#[test]
fn the_callbacks_run_the_bodies_the_tests_drive() {
    let compact = |name: &str| -> String {
        method(name).chars().filter(|glyph| !glyph.is_whitespace()).collect()
    };
    let turn = compact("new_events_turn");
    for call in [
        "self.new_events_service(",
        "ActiveEventLoop::exiting,Instant::now,",
        "app.new_events(active,cause)",
        "probe.inject_typing(active)",
    ] {
        assert!(turn.contains(call), "{call}: {turn}");
    }
    let service = compact("new_events_service");
    let forwarded = service.find("self.forward(").expect("the forward");
    let read = service.find("letnow=clock();").expect("the clock read");
    let admitted = service.find("self.early_typing_admits(ready,now,exiting(event_loop))");
    assert!(forwarded < read && read < admitted.expect("the admission"), "{service}");
    let waits = compact("about_to_wait_turn");
    let scanned =
        waits.find("self.maybe_scan(Instant::now(),ScanTrigger::Harness);").expect("scan");
    assert!(scanned < waits.find("self.advance(event_loop);").expect("advance"));
    assert!(compact("advance_steps").contains("self.drive(event_loop,Instant::now());"));
    let drive = compact("drive");
    assert!(drive.contains("if!self.driver_due_by(now){return;}"), "{drive}");
    assert!(drive.contains("DriverState::Typing(_)=>self.inject_typing(event_loop)"), "{drive}");
    assert!(compact("inject_typing").contains("self.type_next(event_loop,Instant::now,"));
}

/// Both builds of a pair ask for one size: the configured grid with its chrome when the display has
/// room, and a fixed share of the display when it does not, whatever size each window opened at.
#[test]
fn both_builds_ask_for_one_window_size() {
    let cell_px = (8.0, 16.0);
    assert_eq!(common_inner_size((120, 20), 20, cell_px, Some((3840, 2160))), (992, 416));
    assert_eq!(common_inner_size((250, 70), 70, cell_px, Some((1024, 768))), (969, 646));
    assert_eq!(common_inner_size((120, 20), 20, cell_px, None), (992, 416));
}

/// S13 compares panes across window heights, so a display too short for the tallest window must
/// shorten the others by the same share: their panes stay within the one row the verdict allows.
#[test]
fn a_short_display_keeps_compared_panes_one_size() {
    let cell_px = (8.0, 17.0);
    for monitor_px in [(1024, 768), (1280, 800), (1440, 900), (1920, 1080), (3840, 2160)] {
        for group in [["default", "sustained-4"].as_slice(), &["wide-8", "wide-16", "wide-32"]] {
            let pane_rows: Vec<i64> = group
                .iter()
                .map(|variant| {
                    let plan = scenarios::plan("S13", variant, false).expect("an S13 variant");
                    let grid = workload::configured_grid(&plan);
                    let tallest_rows = scenarios::compared_rows(&plan, grid.1);
                    let (_, height) =
                        common_inner_size(grid, tallest_rows, cell_px, Some(monitor_px));
                    let stacked = scenarios::s13_wide_rows(variant)
                        .unwrap_or(if *variant == "sustained-4" { 4 } else { 2 });
                    // Three rows is what the band, tab bar and padding take at this cell size.
                    ((height as f32 / cell_px.1 - 3.0) / stacked as f32).floor() as i64
                })
                .collect();
            let (least, most) = (pane_rows.iter().min().unwrap(), pane_rows.iter().max().unwrap());
            assert!(most - least <= 1, "{monitor_px:?} {group:?}: {pane_rows:?}");
        }
    }
}

/// A pane-matrix run is compared only with runs of the same pane count, and its workload needs rows,
/// so it takes all the room the display has instead of a shorter window's share.
#[test]
fn a_matrix_window_does_not_shrink_with_the_stacked_ones() {
    let stacked = scenarios::plan("S13", "wide-16", false).expect("an S13 variant");
    let matrix = scenarios::MatrixCell::parse("16:all").expect("a matrix cell").plan();
    assert_eq!(matrix.scenario, "S13", "the matrix runs the same scenario");
    assert_eq!(scenarios::compared_rows(&stacked, 20), 40);
    assert_eq!(scenarios::compared_rows(&matrix, 20), 20);
}
