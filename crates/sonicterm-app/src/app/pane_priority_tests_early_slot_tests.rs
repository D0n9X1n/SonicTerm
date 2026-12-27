//! Early timer-paced echoes against the armed wake, the slot they take and every other gate, on
//! the software path and on hardware without a display link. A linked window keeps its ticks.

use super::*;
use crate::app::{
    frame_counters::DeferRule, mod_tests::InputTestApp, output_event::OutputEvent, redraw::DueCause,
};

const PERIOD_MS: u64 = 25;

/// What paces the window's streaming frames.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pacing {
    Software,
    HardwareTimer,
    DisplayLink,
}

/// Both paths the timer paces; the software period is fixed and the monitor gets the same one.
const TIMER_PATHS: [Pacing; 2] = [Pacing::Software, Pacing::HardwareTimer];

struct SilentLink;
impl crate::app::display_link::DisplayLinkSource for SilentLink {
    fn set_running(&mut self, _: bool) {}
    fn set_preferred_period(&mut self, _: Duration) {}
}

/// One foreground window: a quiet active pane under streaming siblings.
struct Desk {
    pacing: Pacing,
    app: InputTestApp,
    owner: WindowId,
    active: u64,
    base: Instant,
    panes: Vec<(u64, ViewKey, ViewProducer<PaneView>, u64)>,
    frames_ms: Vec<u64>,
    frames_with_echo_ms: Vec<u64>,
    /// How long each frame occupies the event loop.
    render_ms: u64,
}

impl Desk {
    fn new(pacing: Pacing, sibling_count: usize) -> Self {
        let (mut app, owner, active) = input_test_app();
        app.set_software_render_degrade(pacing == Pacing::Software);
        let base = test_base();
        let mut ids: Vec<u64> =
            (0..sibling_count).map(|_| split(&mut app, owner, active)).collect();
        ids.push(active);
        let panes = ids
            .into_iter()
            .map(|pane_id| {
                let (key, producer) = prepare(&mut app, owner, pane_id, base);
                (pane_id, key, producer, 0)
            })
            .collect();
        let mut desk = Self {
            pacing,
            app,
            owner,
            active,
            base,
            panes,
            frames_ms: Vec::new(),
            frames_with_echo_ms: Vec::new(),
            render_ms: 0,
        };
        for index in 0..=sibling_count {
            desk.install(index);
        }
        desk.window().redraw.monitor_period = Duration::from_millis(PERIOD_MS);
        if pacing == Pacing::DisplayLink {
            desk.app.install_display_link(owner, Box::new(SilentLink));
        }
        desk
    }

    fn pacing_clock(&mut self) -> Instant {
        let software = self.pacing == Pacing::Software;
        self.window().pacing_clock(software)
    }

    fn window(&mut self) -> &mut WindowState {
        self.app.registry.windows.get_mut(&self.owner).unwrap()
    }

    fn install(&mut self, index: usize) {
        let (pane_id, key, ..) = self.panes[index];
        let pane = self.app.registry.pane_mut(pane_id).unwrap();
        let taken = Arc::clone(pane.committed_view(key).unwrap());
        pane.install_display_view(&taken);
    }

    /// One worker batch: parsed, published, adopted and announced to the event loop.
    fn batch(&mut self, index: usize, bytes: &[u8], now_ms: u64) {
        let (pane_id, key, producer, generation) = &mut self.panes[index];
        *generation += 1;
        output(&self.app, *pane_id, bytes);
        publish(&mut self.app, *pane_id, producer, *key, *generation);
        let event = OutputEvent::Pane { window_id: self.owner, pane_id: *pane_id };
        self.install(index);
        self.app.service_output_event(event, at_ms(self.base, now_ms));
    }

    fn flood(&mut self, now_ms: u64) {
        for index in 0..self.panes.len() - 1 {
            self.batch(index, b"flood\r\n", now_ms);
        }
    }

    /// Accept a key press on the active pane without its echo.
    fn press(&mut self) {
        self.app.wait_for_input_queues();
        let writes = vec![key_write(self.active, vec![b'a'])];
        let routes = self.app.dispatch_pressed_keys(self.owner, PHYSICAL, false, false, writes);
        assert!(routes.contains_key(&self.active));
    }

    fn echo(&mut self, now_ms: u64) {
        self.batch(self.panes.len() - 1, b"a", now_ms);
    }

    fn edit_pending(&mut self) -> bool {
        self.window().redraw.priority.has_pending()
    }

    /// Run one event-loop turn: due work, then a requested frame, then the armed deadlines.
    fn turn(&mut self, now_ms: u64) -> bool {
        let now = at_ms(self.base, now_ms);
        set_fake_now(now);
        self.app.service_redraw_due(now);
        let mut drawn = false;
        if self.window().redraw.request_in_flight {
            let echo_shown = self.edit_pending();
            drawn = self.app.admit_installed_redraw(self.owner);
            if drawn {
                let snapshot = self.app.snapshot_window_redraw_at(self.owner, now).unwrap();
                self.app.finish_window_redraw(
                    self.owner,
                    &snapshot,
                    FrameSettlement::Presented,
                    now + Duration::from_millis(self.render_ms),
                );
                self.frames_ms.push(now_ms);
                if echo_shown {
                    self.frames_with_echo_ms.push(now_ms);
                }
            }
        }
        self.app.redraw_due = self.app.frame_due_work_at(now);
        drawn
    }

    /// The armed frame deadline, in whole milliseconds from the start.
    fn wake_ms(&self) -> Option<u64> {
        self.app
            .redraw_due
            .iter()
            .find(|work| work.owner == Some(self.owner) && work.cause == DueCause::Frame)
            .map(|work| work.deadline.duration_since(self.base).as_millis() as u64)
    }

    /// Stream every sibling each other millisecond and type every `key_every_ms`, echoed 1 ms later.
    /// Events queue while a frame renders, as they do behind a synchronous present.
    fn run(&mut self, end_ms: u64, key_every_ms: Option<u64>) {
        let mut busy_until_ms = 0;
        for now_ms in 1..=end_ms {
            set_fake_now(at_ms(self.base, now_ms));
            let since_key = key_every_ms.map(|every| now_ms % every);
            if since_key == Some(5) {
                self.press();
            }
            if since_key == Some(6) {
                self.echo(now_ms);
            }
            if now_ms % 2 == 0 {
                self.flood(now_ms);
            }
            if now_ms >= busy_until_ms && self.turn(now_ms) {
                busy_until_ms = now_ms + self.render_ms;
            }
        }
    }

    fn longest_gap_ms(&self) -> u64 {
        self.frames_ms.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap()
    }
}

// The echo joins an armed flood wake only by moving that frame forward: it draws at once, the
// slot it left stays empty, and the flood continues one period after that slot.
#[test]
fn real_pty_early_echo_during_a_flood_takes_the_next_slot() {
    if isolated() {
        return;
    }
    for pacing in TIMER_PATHS {
        let mut desk = Desk::new(pacing, 1);
        desk.flood(2);
        assert!(!desk.turn(2));
        assert_eq!(desk.wake_ms(), Some(PERIOD_MS));
        desk.press();
        assert!(!desk.turn(4), "a key without its echo asks for no frame");
        desk.echo(6);
        assert!(desk.turn(6), "the echo draws without waiting for the armed wake");
        for now_ms in 7..=60 {
            desk.flood(now_ms);
            desk.turn(now_ms);
        }
        assert_eq!(desk.frames_ms, [6, 2 * PERIOD_MS]);
    }
}

// A second echo inside the period waits for one full period after the first early frame. It still
// leads the flood's own slot, and its wake is armed even if no other output arrives.
#[test]
fn real_pty_early_second_echo_in_a_period_waits_for_its_own_wake() {
    if isolated() {
        return;
    }
    for pacing in TIMER_PATHS {
        let mut desk = Desk::new(pacing, 1);
        desk.flood(2);
        desk.turn(2);
        desk.press();
        desk.echo(6);
        assert!(desk.turn(6));
        set_fake_now(at_ms(desk.base, 8));
        desk.press();
        desk.echo(9);
        assert!(!desk.turn(9), "one early frame per period");
        assert_eq!(desk.wake_ms(), Some(6 + PERIOD_MS));
        assert!(!desk.turn(5 + PERIOD_MS));
        assert!(desk.turn(6 + PERIOD_MS));
        assert_eq!(desk.frames_with_echo_ms, [6, 6 + PERIOD_MS]);
        desk.flood(7 + PERIOD_MS);
        desk.turn(7 + PERIOD_MS);
        assert_eq!(desk.wake_ms(), Some(3 * PERIOD_MS), "both echoes used up a slot");
    }
}

// Without input the flood keeps one frame per period, also after an edit that never echoes.
#[test]
fn real_pty_early_flood_without_a_visible_echo_keeps_its_cadence() {
    if isolated() {
        return;
    }
    for pacing in TIMER_PATHS {
        for silent_key in [false, true] {
            let mut desk = Desk::new(pacing, 1);
            for now_ms in 1..=100 {
                set_fake_now(at_ms(desk.base, now_ms));
                if silent_key && now_ms == 30 {
                    desk.press();
                }
                desk.flood(now_ms);
                desk.turn(now_ms);
            }
            assert_eq!(desk.frames_ms, [25, 50, 75, 100], "{pacing:?} silent_key={silent_key}");
        }
    }
}

// Typing beside three streaming panes adds no frame over the same flood alone, shows every echo
// in the turn it arrives, and never leaves the streaming panes two periods without a frame.
#[test]
fn real_pty_early_typing_beside_streaming_panes_adds_no_frames() {
    if isolated() {
        return;
    }
    const END_MS: u64 = 1_000;
    for pacing in TIMER_PATHS {
        let mut quiet = Desk::new(pacing, 3);
        quiet.run(END_MS, None);
        for key_every_ms in [30, 40, 70] {
            let mut typed = Desk::new(pacing, 3);
            typed.run(END_MS, Some(key_every_ms));
            assert!(
                typed.frames_ms.len() <= quiet.frames_ms.len() + 1,
                "{pacing:?} key every {key_every_ms} ms: {} frames against {}",
                typed.frames_ms.len(),
                quiet.frames_ms.len()
            );
            assert!(typed.longest_gap_ms() < 2 * PERIOD_MS);
            let echoes: Vec<u64> =
                (1..=END_MS).filter(|now_ms| now_ms % key_every_ms == 6).collect();
            for echo_ms in echoes {
                assert!(typed.frames_ms.contains(&echo_ms), "echo at {echo_ms} ms waited");
            }
        }
    }
}

// Frames that outlast a period still leave the event loop its idle share: an early frame moves the
// wait behind it, and repeated early frames never stretch that wait to two periods.
#[test]
fn real_pty_early_slow_frames_keep_the_rate_and_bound_the_wait() {
    if isolated() {
        return;
    }
    const END_MS: u64 = 3_000;
    const RENDER_MS: u64 = 40;
    for pacing in TIMER_PATHS {
        let mut quiet = Desk::new(pacing, 1);
        quiet.render_ms = RENDER_MS;
        quiet.run(END_MS, None);
        for key_every_ms in [30, 50, 90] {
            let mut typed = Desk::new(pacing, 1);
            typed.render_ms = RENDER_MS;
            typed.run(END_MS, Some(key_every_ms));
            assert!(
                typed.frames_ms.len() <= quiet.frames_ms.len() + 1,
                "{pacing:?} key every {key_every_ms} ms: {} frames against {}",
                typed.frames_ms.len(),
                quiet.frames_ms.len()
            );
            assert!(typed.longest_gap_ms() < RENDER_MS + 2 * PERIOD_MS);
        }
    }
}

// An echo whose slot is already due is the ordinary frame: it takes no later slot and leaves the
// next early frame available.
#[test]
fn real_pty_early_echo_on_an_idle_window_borrows_nothing() {
    if isolated() {
        return;
    }
    for pacing in TIMER_PATHS {
        let mut desk = Desk::new(pacing, 0);
        set_fake_now(at_ms(desk.base, 40));
        desk.press();
        desk.echo(41);
        assert!(desk.turn(41));
        let priority = &desk.window().redraw.priority;
        assert_eq!((priority.last_attempt, priority.borrowed_slot), (None, None));
        let frame = at_ms(desk.base, 41);
        assert_eq!(desk.pacing_clock(), frame);
    }
}

// An early attempt that never reaches the screen uses up no slot. The retry runs one period after
// the attempt, and the same echo gets no second early attempt.
#[test]
fn real_pty_early_unpresented_echo_leaves_the_attempt_clock_in_charge() {
    use sonicterm_gpu::core::SurfaceRetryReason;
    if isolated() {
        return;
    }
    for pacing in TIMER_PATHS {
        for outcome in
            [FrameSettlement::Failed, FrameSettlement::SurfaceRetry(SurfaceRetryReason::Timeout)]
        {
            let mut desk = Desk::new(pacing, 1);
            desk.press();
            desk.echo(6);
            let now = at_ms(desk.base, 6);
            set_fake_now(now);
            assert!(desk.app.admit_installed_redraw(desk.owner));
            let snapshot = desk.app.snapshot_window_redraw_at(desk.owner, now).unwrap();
            desk.app.finish_window_redraw(desk.owner, &snapshot, outcome, now);
            assert!(!desk.edit_pending());
            assert_eq!(desk.pacing_clock(), now);
            desk.flood(7);
            assert!(!desk.turn(7));
            assert_eq!(desk.wake_ms(), Some(6 + PERIOD_MS));
            assert!(!desk.turn(5 + PERIOD_MS));
            assert!(desk.turn(6 + PERIOD_MS));
        }
    }
}

// Cover, an open synchronized update, a contention floor, an active composition, scrolled-back
// history and a replaced view each keep the echo from leading its frame.
#[test]
fn real_pty_early_echo_obeys_cover_sync_retry_ime_history_and_stale_views() {
    use crate::app::spawn_pane::{pack_sync_deadline, sync_word_of};
    use sonicterm_vt::vt::SyncState;
    if isolated() {
        return;
    }
    for pacing in TIMER_PATHS {
        for case in
            ["none", "cover", "hidden", "sync", "contention", "ime", "history", "stale", "back"]
        {
            let mut desk = Desk::new(pacing, 1);
            let (owner, active) = (desk.owner, desk.active);
            desk.flood(2);
            desk.turn(2);
            desk.press();
            let retry = at_ms(desk.base, 20);
            match case {
                "sync" => {
                    let pane = &desk.window().panes[&active];
                    let open = SyncState { set: true, epoch: 1, resets: 0 };
                    pane.sync_deadline_word.store(pack_sync_deadline(1, retry), Ordering::Relaxed);
                    pane.sync_word.store(sync_word_of(open), Ordering::Release);
                }
                "contention" => desk.window().retry_not_before = Some(retry),
                "ime" => desk.app.handle_window_ime(owner, Ime::Preedit("composing".into(), None)),
                "stale" => desk.app.registry.pane(active).unwrap().display_changed(),
                "back" => desk.app.registry.frontmost_window = None,
                _ => {}
            }
            if case == "stale" {
                // The replaced style keeps the old view installed, so only the new output is announced.
                output(&desk.app, active, b"a");
                let pane = desk.app.registry.pane(active).unwrap();
                pane.output_generation.fetch_add(1, Ordering::Release);
                let event = OutputEvent::Pane { window_id: owner, pane_id: active };
                desk.app.service_output_event(event, at_ms(desk.base, 6));
            } else {
                desk.echo(6);
            }
            match case {
                // Each of these withdraws or replaces the view, so it follows an installed echo.
                "cover" => desk.app.handle_window_occlusion(owner, true),
                "hidden" => desk.window().hidden = true,
                "history" => {
                    desk.window().panes.get_mut(&active).unwrap().viewport_top_abs = Some(0);
                }
                _ => {}
            }
            assert_eq!(desk.turn(6), case == "none", "{pacing:?} {case}");
            assert_eq!(
                desk.window().redraw.priority.last_attempt.is_some(),
                case == "none",
                "{pacing:?} {case}"
            );
            let rule = match case {
                "none" | "cover" | "hidden" => continue,
                "sync" => DeferRule::Sync,
                "contention" => DeferRule::Contention,
                _ => DeferRule::Streaming,
            };
            assert_eq!(desk.window().redraw.deferred_rule, Some(rule), "{pacing:?} {case}");
            assert!(!desk.turn(7), "{pacing:?} {case}: the refused echo starts no frame loop");
            assert!(desk.wake_ms().unwrap() > 7, "{pacing:?} {case}");
        }
    }
}

// An unpaced input frame between the early echo and its slot leaves the charge in place, so it
// cannot buy the stream an earlier frame. A frame that owes a retry drops the charge, because the
// retry wakes one period after its attempt and must be admitted then.
#[test]
fn real_pty_early_echo_charge_survives_input_frames_but_not_a_retry() {
    use sonicterm_gpu::core::SurfaceRetryReason;
    if isolated() {
        return;
    }
    let retry = FrameSettlement::SurfaceRetry(SurfaceRetryReason::Timeout);
    for (outcome, wake_ms) in [(FrameSettlement::Presented, 2 * PERIOD_MS), (retry, 8 + PERIOD_MS)]
    {
        let mut desk = Desk::new(Pacing::HardwareTimer, 1);
        desk.press();
        desk.echo(6);
        assert!(desk.turn(6));
        let now = at_ms(desk.base, 8);
        set_fake_now(now);
        desk.app.mark_window_redraw(desk.owner, RedrawCause::Input);
        assert!(desk.app.admit_installed_redraw(desk.owner), "pure input is not paced");
        let snapshot = desk.app.snapshot_window_redraw_at(desk.owner, now).unwrap();
        desk.app.finish_window_redraw(desk.owner, &snapshot, outcome, now);
        desk.flood(9);
        assert!(!desk.turn(9));
        assert_eq!(desk.wake_ms(), Some(wake_ms), "{outcome:?}");
        assert!(!desk.turn(wake_ms - 1));
        assert!(desk.turn(wake_ms));
    }
}

// A window with a display link takes no slot: the echo waits for the pending tick, the fallback
// stays two periods after the last frame even beside a charge left by another mode, and the tick's
// frame spends the edit as an ordinary one.
#[test]
fn real_pty_display_link_pacing_takes_no_early_slot() {
    if isolated() {
        return;
    }
    let mut desk = Desk::new(Pacing::DisplayLink, 1);
    desk.flood(2);
    assert!(!desk.turn(2));
    assert_eq!(desk.window().redraw.pacing, Some(PacingMode::Link));
    assert_eq!(desk.wake_ms(), Some(2 * PERIOD_MS));
    desk.app.sync_display_links();
    desk.window().redraw.priority.borrowed_slot = Some(at_ms(desk.base, 20));
    desk.press();
    desk.echo(6);
    assert!(!desk.turn(6), "the echo waits for the tick");
    assert_eq!(desk.wake_ms(), Some(2 * PERIOD_MS));
    assert!(desk.edit_pending());
    let live = desk.window().redraw.link_live.unwrap();
    set_fake_now(at_ms(desk.base, 9));
    desk.app.handle_display_link_tick(desk.owner, live, at_ms(desk.base, 9));
    assert!(desk.turn(9), "the tick admits the frame that carries the echo");
    assert!(!desk.edit_pending());
    assert!(desk.window().redraw.priority.last_attempt.is_none());
    assert_eq!(desk.pacing_clock(), at_ms(desk.base, 9));
    desk.flood(10);
    assert!(!desk.turn(10));
    assert_eq!(desk.wake_ms(), Some(9 + 2 * PERIOD_MS));
}
