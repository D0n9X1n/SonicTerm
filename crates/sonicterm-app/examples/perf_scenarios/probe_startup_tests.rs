//! Headless launch checks. The parser, tab, ownership checks and attribution are real; the
//! fixture supplies native identity, renderer observations and clocks, not a presentation verdict.

use super::*;
use sonicterm_app::app::synthetic_main_window_id;
use sonicterm_gpu::core::{PaneLayoutSnapshot, PresentedDamage, PresentedDamageRecorder};
use sonicterm_render_model::PixelRect;

pub(super) enum OwnerWindow {
    Native(Arc<Window>),
    Headless,
}

impl OwnerWindow {
    pub(super) fn id(&self) -> WindowId {
        match self {
            Self::Native(window) => window.id(),
            Self::Headless => synthetic_main_window_id(),
        }
    }

    pub(super) fn facts(&self, window: Option<&Arc<Window>>, attached: bool) -> (bool, bool) {
        match self {
            Self::Native(native) => (
                native.is_visible() == Some(true)
                    && window.is_some_and(|current| Arc::ptr_eq(current, native)),
                attached,
            ),
            Self::Headless => (window.is_none(), true),
        }
    }
}

impl std::ops::Deref for OwnerWindow {
    type Target = Arc<Window>;

    fn deref(&self) -> &Self::Target {
        let Self::Native(window) = self else { panic!("headless test entered AppKit") };
        window
    }
}

const SURFACE: PixelRect = PixelRect { x: 0, y: 0, w: 820, h: 510 };

#[derive(Default)]
pub(super) struct DrawReadings {
    seq: u64,
    device: u64,
    layout: Option<PaneLayoutSnapshot>,
    damage: PresentedDamageRecorder,
    ink: Option<PixelRect>,
    emit: bool,
    rows: Vec<(u64, Vec<u16>)>,
    hit: Option<(u64, u16, u16)>,
}

impl DrawReadings {
    fn record(&mut self, pane: u64, row: u16, col: u16, damage: PixelRect) {
        self.seq += 1;
        self.layout = Some(PaneLayoutSnapshot {
            id: pane,
            origin_x_logical: 10.0,
            origin_y_logical: 20.0,
            w_logical: 800.0,
            h_logical: 480.0,
            cell_w_logical: 10.0,
            cell_h_logical: 20.0,
            cols: 80,
            rows: 24,
        });
        self.damage.record(|| PresentedDamage { first_frame: false, damage, surface: SURFACE });
        self.hit = Some((pane, row, col));
        self.ink = Some(PixelRect { x: 10, y: 20 + 20 * i32::from(row), w: 800, h: 20 });
        if self.emit {
            self.rows = vec![(pane, vec![row])];
        }
    }

    pub(super) fn pane_layout(&self, pane: u64) -> Option<PaneLayoutSnapshot> {
        self.layout.filter(|layout| layout.id == pane)
    }

    pub(super) fn __enable_emitted_rows(&mut self) {
        self.emit = true;
    }

    pub(super) fn __enable_presented_damage(&mut self) {
        self.damage.enable();
    }

    pub(super) fn __take_presented_damage(&mut self) -> Option<PresentedDamage> {
        self.damage.take()
    }

    pub(super) fn __test_row_ink(&self, pane: u64, row: u16) -> Option<PixelRect> {
        self.ink.filter(|ink| self.pane_layout(pane).is_some() && ink.y == 20 + 20 * i32::from(row))
    }

    pub(super) fn surface_size(&self) -> (u32, u32) {
        (SURFACE.w, SURFACE.h)
    }

    pub(super) fn pixel_to_pane_cell(&self, left: f32, top: f32) -> Option<(u64, u16, u16)> {
        self.hit.filter(|&(_, row, col)| {
            left == 15.0 + 10.0 * f32::from(col) && top == 30.0 + 20.0 * f32::from(row)
        })
    }

    pub(super) fn __take_emitted_rows(&mut self) -> Vec<(u64, Vec<u16>)> {
        std::mem::take(&mut self.rows)
    }

    pub(super) fn successful_frame_count(&self) -> u64 {
        self.seq
    }

    pub(super) fn device_generation(&self) -> u64 {
        self.device
    }
}

fn owner(app: &mut App, role: usize) -> Owner {
    let pane = app.__test_seed_tab(KINDS[role]);
    let state = &app.main_panes().unwrap()[&pane];
    *state.redraw_target.lock() = Some(synthetic_main_window_id());
    Owner {
        window: OwnerWindow::Headless,
        renderer: DrawReadings { seq: 7, device: 2, ..Default::default() },
        parser: Arc::clone(&state.parser),
        banner: workload::sentinel_line(role, "nonce"),
        prompt: format!("perf-{role}-nonce> "),
        input: None,
        retained_inject_ns: None,
        case: Case {
            kind: KINDS[role],
            role,
            pane,
            window: [7, 7, 8, 9][role],
            start_ns: 0,
            visible_ns: 1,
            content_ns: None,
            content_seq: None,
            content_stamp: None,
            shell_ns: None,
            inject_ns: None,
            echo_ns: None,
            echo_seq: None,
            echo_stamp: None,
        },
    }
}

fn fixture() -> (App, Box<Launch>) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let mut launch = Launch::new(Instant::now());
    launch.origin_unix_ns = Some(1000);
    launch.clocks = Some((10, 1010));
    launch.owners.push(owner(&mut app, 0));
    (app, launch)
}

const BANNER: &[u8] = b"PERF_DONE 0 nonce\r\n";
const PROMPT: &[u8] = b"perf-0-nonce> ";

/// A banner proves content but not shell readiness. Only a fresh echo on the armed row counts.
#[test]
fn startup_observation_requires_prompt_identity_and_a_new_stamp() {
    let (app, mut launch) = fixture();
    let owner = launch.active().unwrap();
    let parser = Arc::clone(&owner.parser);
    parser.lock().advance(BANNER);
    let banner = owner.observe(&app, 2).unwrap();
    assert_eq!((banner.row, banner.col, banner.size), (0, 16, (80, 24)));
    assert_eq!(owner.case.shell_ns, None);
    assert_eq!(owner.arm(&app, false), Ok(None));
    parser.lock().advance(PROMPT);
    assert!(owner.observe(&app, 3).is_some());
    assert_eq!(owner.arm(&app, false), Ok(Some('a')));
    assert!(owner.observe(&app, 4).is_none());
    let (identity, target, previous) = owner.input.unwrap();
    assert_eq!((target.abs_row, target.col), (1, 14));
    parser.lock().advance(b"a");
    let echo = owner.observe(&app, 5).unwrap();
    assert!(echo.stamp > previous);
    assert_eq!((echo.row, echo.col, owner.case.shell_ns), (1, 14, Some(3)));
    owner.input = Some((identity, target, echo.stamp));
    assert!(owner.observe(&app, 6).is_none());
    owner.input = Some((
        RowIdentity { screen_epoch: identity.screen_epoch + 1, ..identity },
        target,
        previous,
    ));
    assert!(owner.observe(&app, 7).is_none());
    // Move back over the matching cell without erasing it: the cursor alone is insufficient.
    parser.lock().advance(b"\x08");
    assert_eq!(owner.arm(&app, false), Err("startup echo target is not fresh"));
}

/// A busy parser defers the read, but a reassigned redraw target must refuse input outright.
#[test]
fn startup_wrong_owner_cannot_observe_or_arm() {
    let (mut app, mut launch) = fixture();
    let other = WindowId::from(81);
    assert!(launch.before(&mut app, other).is_none());
    let owner = launch.active().unwrap();
    let parser = Arc::clone(&owner.parser);
    parser.lock().advance(BANNER);
    parser.lock().advance(PROMPT);
    let held = parser.lock();
    assert!(owner.observe(&app, 2).is_none());
    assert_eq!(owner.arm(&app, false), Ok(None));
    drop(held);
    let target = &app.main_panes().unwrap()[&owner.case.pane].redraw_target;
    *target.lock() = Some(other);
    assert!(owner.observe(&app, 3).is_none());
    assert_eq!(owner.case.shell_ns, None);
    assert_eq!(owner.arm(&app, false), Err("startup input lost its owner"));
    assert!(owner.input.is_none());
    *target.lock() = Some(synthetic_main_window_id());
    assert!(owner.observe(&app, 4).is_some());
    assert_eq!(owner.arm(&app, false), Ok(Some('a')));
}

/// The last banner cell lies at (175, 30). Its half-open damage, ink, hit and emission must agree.
#[test]
fn startup_drawn_requires_the_exact_emitted_cell() {
    let (app, mut launch) = fixture();
    let owner = launch.active().unwrap();
    owner.parser.lock().advance(BANNER);
    let marker = owner.observe(&app, 2).unwrap();
    let pane = owner.case.pane;
    for case in ["hit", "edge", "ink", "emission", "sibling", "size", "cell"] {
        let damage = PixelRect { x: 170, y: 20, w: if case == "edge" { 5 } else { 6 }, h: 11 };
        let mut readings = DrawReadings::default();
        readings.__enable_presented_damage();
        readings.__enable_emitted_rows();
        readings.record(pane, 0, 16, damage);
        match case {
            "ink" => readings.ink.as_mut().unwrap().w = 10,
            "emission" => readings.rows[0].1 = vec![1],
            "sibling" => readings.rows[0].0 += 1,
            "size" => readings.layout.as_mut().unwrap().cols -= 1,
            "cell" => readings.hit = Some((pane + 1, 0, 16)),
            _ => {}
        }
        assert_eq!(drawn(&mut readings, pane, marker), case == "hit", "{case}");
        assert!(!drawn(&mut readings, pane, marker), "no repeated damage credit");
    }
}

/// A successful redraw is unattributable if the banner arrived during it, changed under it,
/// lost the device, skipped a sequence or only reused damage from an earlier frame.
#[test]
fn startup_rejects_raced_marker_and_unrelated_presents() {
    for case in ["arrived", "changed", "device", "gap", "reblit", "idle"] {
        let (mut app, mut launch) = fixture();
        let parser = Arc::clone(&launch.owners[0].parser);
        if case != "arrived" {
            parser.lock().advance(BANNER);
        }
        let pane = launch.owners[0].case.pane;
        let readings = &mut launch.owners[0].renderer;
        readings.__enable_presented_damage();
        readings.record(pane, 0, 16, SURFACE);
        let frame = launch.before(&mut app, synthetic_main_window_id()).unwrap();
        assert_eq!((frame.seq, frame.device), (8, 2));
        assert_eq!(frame.marker.is_some(), case != "arrived");
        let readings = &mut launch.owners[0].renderer;
        if case == "reblit" {
            readings.seq += 1;
            readings.rows = vec![(pane, vec![0])];
        } else if case != "idle" {
            readings.record(pane, 0, 16, SURFACE);
        }
        match case {
            "arrived" => {
                parser.lock().advance(BANNER);
            }
            "changed" => {
                parser.lock().advance(b"unrelated output");
            }
            "device" => readings.device += 1,
            "gap" => readings.seq += 1,
            _ => {}
        }
        let result = launch.after(&mut app, frame, launch.origin + Duration::from_nanos(20));
        assert_eq!(
            result,
            if case == "idle" { Ok(()) } else { Err("unattributable startup presentation") },
            "{case}"
        );
        assert_eq!(launch.owners[0].case.content_ns, None);
    }
}

/// A second controlled character on the restored first pane has its own endpoint. The original
/// case is immutable even with three other completed owners behind it.
#[test]
fn startup_retained_echo_preserves_first_input_and_gates_completion() {
    let (mut app, mut launch) = fixture();
    let main = synthetic_main_window_id();
    let pane = launch.owners[0].case.pane;
    let parser = Arc::clone(&launch.owners[0].parser);
    parser.lock().advance(BANNER);
    parser.lock().advance(PROMPT);
    let present = |app: &mut App, launch: &mut Launch, row, col, end_ns| {
        let frame = launch.before(app, main).unwrap();
        let marker = frame.marker.unwrap();
        assert_eq!((marker.row, marker.col), (row, col));
        launch.active().unwrap().renderer.record(pane, row, col, SURFACE);
        launch.after(app, frame, launch.origin + Duration::from_nanos(end_ns)).unwrap();
        marker.stamp
    };
    let banner = present(&mut app, &mut launch, 0, 16, 20);
    let first = launch.active().unwrap();
    assert_eq!(
        (first.case.content_ns, first.case.content_seq, first.case.content_stamp),
        (Some(20), Some(8), Some(banner))
    );
    assert_eq!(first.case.shell_ns, Some(10));
    assert_eq!(first.arm(&app, false), Ok(Some('a')));
    first.case.inject_ns = Some(30);
    parser.lock().advance(b"a");
    let echo = present(&mut app, &mut launch, 1, 14, 40);
    let first = launch.active().unwrap();
    assert!(first.input.is_none());
    assert_eq!(
        (first.case.echo_ns, first.case.echo_seq, first.case.echo_stamp),
        (Some(40), Some(9), Some(echo))
    );
    let original = launch.document()["cases"][0].clone();
    for role in 1..4 {
        let mut sibling = owner(&mut app, role);
        sibling.case.echo_ns = Some(50 + role as u64);
        launch.owners.push(sibling);
    }
    assert!(app.__test_invoke_activate_main_tab(0));
    launch.retained = true;
    launch.adopted_window = Some(8);
    assert!(!launch.complete());
    let restored = launch.active().unwrap();
    assert_eq!(restored.case.pane, pane);
    restored.prompt.push('a');
    assert_eq!(restored.arm(&app, true), Ok(Some('b')));
    restored.retained_inject_ns = Some(60);
    assert!(restored.observe(&app, 61).is_none());
    parser.lock().advance(b"b");
    let retained = present(&mut app, &mut launch, 1, 15, 70);
    assert!(retained > echo);
    assert_eq!(launch.document()["cases"][0], original);
    assert_eq!(
        launch.document()["existing"],
        json!({"window":7, "pane":pane, "inject_ns":60,
        "echo_ns":70, "echo_seq":10, "echo_stamp":retained})
    );
    assert!(launch.before(&mut app, main).is_none());
    launch.clocks = Some((70, 1070));
    assert!(launch.complete());
    launch.adopted_window = None;
    assert!(!launch.complete());
    launch.adopted_window = Some(8);
    let mut last = launch.owners.pop().unwrap();
    assert!(!launch.complete());
    last.case.echo_ns = None;
    launch.owners.push(last);
    assert!(!launch.complete());
    launch.owners[3].case.echo_ns = Some(53);
    launch.clocks = Some((70, 1_001_070));
    assert!(launch.complete());
    launch.clocks = Some((70, 1_001_071));
    assert!(!launch.complete());
}
