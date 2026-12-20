//! Each role owns a fresh workerless App. Only a native redraw may drive a proof step.

use std::{
    path::Path,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use sonicterm_app::app::App;
use sonicterm_cfg::{
    config::{BackdropKind, Config, CursorAnimation, ScrollbarMode, CONFIG_DIR_ENV},
    keymap::{Action, Direction, Keymap},
    theme::Theme,
};
use sonicterm_gpu::core::{
    unpad_readback_rows, GlyphAtlasStart, GpuRenderer, PaneLayoutSnapshot, PresentOutcome,
    PresentedDamage, RendererSettings, SurfaceAppearance, SurfaceRetryReason,
};
use sonicterm_render_model::{InlineImage, PixelRect};
use sonicterm_types::{Cell, CellFlags, Color};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS},
    window::{Window, WindowId, WindowLevel},
};

#[path = "dispatch.rs"]
mod dispatch;

const CASE_LIMIT: Duration = Duration::from_secs(30);
const MAP_LIMIT: Duration = Duration::from_secs(5);
const EDIT_ROW: u16 = 4;
const LIVE_ROW: u16 = 8;
const IMAGE_COL: u16 = 12;
const IMAGE_SIZE: u32 = 16;

// Read only metadata: no parser, media, adoption, clearance or event-loop service here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Publication {
    serial: u64,
    installed: u64,
    live: u64,
    observed: u64,
    pending: bool,
}

fn publication(app: &App, owner: WindowId, pane: u64) -> Result<Publication> {
    let (serial, installed, live, observed, pending) = app
        .__test_projected_publication(owner, pane)
        .context("missing installed pane publication")?;
    Ok(Publication { serial, installed, live, observed, pending })
}

// A wedged native call cannot service a winit deadline. The independent bound includes
// renderer construction, device polling, event-loop shutdown and destruction of both Apps.
fn bounded(run: impl FnOnce() -> Result<()>) -> Result<()> {
    std::thread::scope(|scope| {
        let (cancel, receiver) = mpsc::channel::<()>();
        scope.spawn(move || {
            if matches!(
                receiver.recv_timeout(Duration::from_secs(75)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                std::process::abort();
            }
        });
        let result = run();
        drop(cancel);
        result
    })
}

pub(super) fn run(path: &Path) -> Result<()> {
    ensure!(MainThreadMarker::new().is_some(), "AppKit requires the main thread");
    ensure!(std::env::var_os("NO_COLOR").is_none(), "BLOCKED: remove inherited NO_COLOR");
    ensure!(path.is_absolute(), "scratch must be absolute");
    let parent = path.parent().context("missing scratch parent")?.canonicalize()?;
    ensure!(parent.starts_with(std::env::temp_dir().canonicalize()?), "scratch outside OS temp");
    // Zero random suffix requests exactly this new directory, never an existing directory.
    let scratch = tempfile::Builder::new()
        .prefix(path.file_name().context("missing scratch name")?)
        .rand_bytes(0)
        .tempdir_in(parent)
        .context("scratch must be fresh")?;
    let config_dir = scratch.path().join("config");
    let logs = scratch.path().join("logs");
    // This standalone process has not started threads, logging, winit or AppKit yet.
    std::env::set_var(CONFIG_DIR_ENV, &config_dir);
    std::env::set_var(sonicterm_logging::path::LOG_DIR_ENV, &logs);
    let idle_dpi = std::env::var_os("SONICTERM_TEST_IDLE_DPI").as_deref() == Some("1".as_ref());
    bounded(|| {
        std::fs::create_dir(&config_dir)?;
        let file = config_dir.join("sonicterm.toml");
        std::fs::write(&file, "[window]\npadding_left = 0.0\npadding_right = 0.0\npadding_top = 0.0\npadding_bottom = 0.0\n")?;
        let mut config = Config::load_strict(&file)?;
        config.window.warm_window_pool = 0;
        config.terminal.cursor_blink = false;
        config.terminal.cursor_animation = CursorAnimation::None;
        config.status_line.enabled = false;
        config.appearance.scrollbar = ScrollbarMode::Never;
        config.appearance.backdrop = BackdropKind::Opaque;
        config.appearance.opacity = 1.0;
        let _logging = sonicterm_logging::init_in(&config.logging, &logs)?;
        let event_loop = EventLoop::builder()
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false)
            .with_default_menu(false)
            .build()?;
        let mut probe = Probe {
            idle_dpi,
            config,
            child: false,
            active: None,
            deadline: Instant::now() + CASE_LIMIT,
            retry_at: None,
            last_retry: None,
            presented: false,
            result: None,
        };
        event_loop.run_app(&mut probe)?;
        probe.result.context("native event loop ended before both roles presented")??;
        Ok(())
    })?;
    scratch.close()?;
    if idle_dpi {
        println!("PASS native projected DPI: main and child; covered and minimized restore");
    } else {
        println!(
            "PASS native projected frames: main and child; retained Metal pixels, not display scanout"
        );
    }
    Ok(())
}

struct Probe {
    idle_dpi: bool,
    config: Config,
    child: bool,
    active: Option<Case>,
    deadline: Instant,
    retry_at: Option<Instant>,
    last_retry: Option<SurfaceRetryReason>,
    presented: bool,
    result: Option<Result<()>>,
}

impl Probe {
    // A case can restart its retained baseline, but never erase a prior presentation or
    // turn a missing native redraw into evidence that the surface was unavailable.
    fn expired(&mut self, events: &ActiveEventLoop) -> bool {
        if Instant::now() < self.deadline {
            return false;
        }
        let verdict = if !self.presented && self.last_retry.is_some() { "BLOCKED" } else { "FAIL" };
        let error = anyhow::anyhow!(
            "{verdict}: native presentation deadline child={} last retry={:?} presented={}",
            self.child,
            self.last_retry,
            self.presented
        );
        self.finish(events, Err(error));
        true
    }

    fn finish(&mut self, events: &ActiveEventLoop, result: Result<()>) {
        self.active = None;
        self.result = Some(result);
        events.exit();
    }

    fn start(&mut self, events: &ActiveEventLoop) {
        match Case::new(events, &self.config, self.child) {
            Ok(case) if self.idle_dpi && case.scale == 1.0 => {
                self.finish(events, Err(anyhow::anyhow!("BLOCKED: DPI needs a scaled display")));
            }
            Ok(case) => {
                if !self.idle_dpi {
                    // The DPI case must earn its own redraw through visibility restoration.
                    case.window.request_redraw();
                }
                self.active = Some(case);
            }
            Err(error) => self.finish(events, Err(error)),
        }
    }
}

impl ApplicationHandler for Probe {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.active.is_none() && self.retry_at.is_none() && self.result.is_none() {
            self.start(events);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.result.is_some() || self.expired(events) {
            return;
        }
        let Some(case) = self.active.as_mut().filter(|case| case.window.id() == id) else { return };
        // Use winit's live writer synchronously. Only a subsequent native redraw can
        // acquire the restored surface after winit has committed the requested size.
        if self.idle_dpi && case.dpi_frames.is_none() {
            if let WindowEvent::ScaleFactorChanged { inner_size_writer, .. } = event {
                if let Err(error) = case.stage_idle_dpi(events, inner_size_writer) {
                    self.finish(events, Err(error));
                }
            }
            return;
        }
        match event {
            WindowEvent::RedrawRequested if self.retry_at.is_none() => {
                let stage = case.stage;
                let step = if self.idle_dpi {
                    case.present_idle_dpi(events, self.last_retry.is_some())
                } else {
                    case.redraw(events, self.deadline)
                };
                match step.with_context(|| format!("child={} {stage:?}", self.child)) {
                    Err(error) => self.finish(events, Err(error)),
                    Ok(Step::Next) => {
                        self.presented = true;
                        case.window.request_redraw();
                    }
                    Ok(Step::Probe(at)) => {
                        self.last_retry = Some(SurfaceRetryReason::Occluded);
                        self.retry_at = Some(at);
                    }
                    Ok(Step::Retry(reason)) => {
                        eprintln!(
                            "native projected retry child={} {stage:?}: {reason:?}",
                            self.child
                        );
                        self.last_retry = Some(reason);
                        // Give the first inactive window time to become drawable. A later failure
                        // loses the retained key, so replay the role under its original deadline.
                        if stage != Stage::Baseline {
                            self.active = None;
                        }
                        self.retry_at = Some(Instant::now() + Duration::from_millis(100));
                    }
                    Ok(Step::Done) if self.child => self.finish(events, Ok(())),
                    Ok(Step::Done) => {
                        self.active = None;
                        self.child = true;
                        self.last_retry = None;
                        self.presented = false;
                        self.deadline = Instant::now() + CASE_LIMIT;
                    }
                }
            }
            // macOS repeats the unchanged size when a window first becomes visible. Only a
            // different size or scale invalidates the recorded geometry.
            WindowEvent::Resized(size) if (size.width, size.height) == case.size => {}
            WindowEvent::ScaleFactorChanged { scale_factor, .. } if scale_factor == case.scale => {}
            WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Resized(_) => {
                self.finish(
                    events,
                    Err(anyhow::anyhow!("native geometry changed during pixel proof")),
                );
            }
            WindowEvent::CloseRequested | WindowEvent::Destroyed | WindowEvent::Focused(true) => {
                self.finish(events, Err(anyhow::anyhow!("fixture closed or took focus")));
            }
            // The fixture never forwards user input or native events to an App command handler.
            _ => {}
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if self.result.is_some() || self.expired(events) {
            return;
        }
        let now = Instant::now();
        if self.idle_dpi && self.retry_at.is_some_and(|at| now >= at) {
            // The production probe owns the retry. Do not issue a fixture redraw here.
            match self.active.as_mut().unwrap().service_dpi_probe() {
                Ok(next) => self.retry_at = next,
                Err(error) => return self.finish(events, Err(error)),
            }
        } else if self.retry_at.is_some_and(|at| now >= at) {
            self.retry_at = None;
            if let Some(case) = self.active.as_mut() {
                // Backend occlusion withdraws the display slots and blocks admission. Service
                // the App's actual Metal probe before requesting another baseline redraw.
                if self.last_retry == Some(SurfaceRetryReason::Occluded) {
                    case.app.__test_collect_and_service_redraw_due(now);
                    if !case
                        .app
                        .__test_window_renderer_mut(case.owner)
                        .is_some_and(|renderer| renderer.device_accepts_gpu_work())
                    {
                        self.finish(
                            events,
                            Err(anyhow::anyhow!("device stopped during surface retry")),
                        );
                        return;
                    }
                    if case.app.__test_projected_publication(case.owner, case.panes[1]).is_none() {
                        self.retry_at = Some(Instant::now() + Duration::from_secs(1));
                    }
                }
                if self.retry_at.is_none() {
                    case.window.request_redraw();
                }
            }
        }
        if self.active.is_none() && self.retry_at.is_none() {
            self.start(events);
        }
        events.set_control_flow(ControlFlow::WaitUntil(
            self.retry_at.unwrap_or(self.deadline).min(self.deadline),
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Baseline,
    Narrow,
    Forced,
    Adopted,
    Dispatch,
}

enum Step {
    Next,
    Probe(Instant),
    Retry(SurfaceRetryReason),
    Done,
}

struct Case {
    app: App,
    window: Arc<Window>,
    owner: WindowId,
    panes: [u64; 2],
    stage: Stage,
    size: (u32, u32),
    scale: f64,
    baseline: Vec<u8>,
    narrow: Vec<u8>,
    edit_serial: Option<u64>,
    dpi_frames: Option<u64>,
}

impl Case {
    fn new(events: &ActiveEventLoop, config: &Config, child: bool) -> Result<Self> {
        let theme = Theme::default();
        let mut app =
            App::__test_new_projected_app(theme.clone(), config.clone(), Keymap::default());
        app.force_frame_counters_on()?;
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_active(false)
                    .with_window_level(WindowLevel::AlwaysOnTop)
                    .with_resizable(false)
                    .with_inner_size(PhysicalSize::new(960, 540))
                    .with_title(format!("SonicTerm projected frame child={child}")),
            )?,
        );
        let scale = window.scale_factor();
        let mut renderer = GpuRenderer::new(
            Arc::clone(&window),
            events,
            &theme,
            RendererSettings {
                font_family: &config.font.family,
                font_dirs: &[],
                font_size: config.font.size,
                line_height_mult: config.font.line_height,
                font_weight_scale: config.font.effective_weight_scale(),
                subpixel_aa: config.font.subpixel_aa,
                padding: [0.0; 4],
                appearance: SurfaceAppearance {
                    backdrop: config.appearance.backdrop,
                    opacity: config.appearance.opacity,
                    scrollbar: ScrollbarMode::Never,
                    panel_padding: 0.0,
                    software_render_mode: config.appearance.software_render_mode,
                },
                role: "native-projected-frame",
                glyph_atlas_start: GlyphAtlasStart::Normal,
            },
        )?;
        check_scale(&window, &renderer, scale)?;
        let (name, backend) = renderer.adapter_summary();
        let software = renderer.is_software_rendering();
        println!(
            "child={child} adapter={name:?} backend={backend} software={software} scale={scale}"
        );
        ensure!(
            !name.trim().is_empty()
                && backend == "Metal"
                && !software
                && !renderer.is_software_render_degraded(),
            "BLOCKED: hardware Metal required"
        );
        renderer.set_cursor_blink(false);
        renderer.set_cursor_glide_allowed(false);
        renderer.set_status_line_visible(false);
        renderer.set_frame_counting(true);
        renderer.__enable_presented_damage();
        renderer.__enable_retained_frame_readback();
        let size = renderer.surface_size();
        let owner = if child {
            app.__test_seed_child_window(&["sibling", "active"])
        } else {
            app.__test_seed_tab("sibling");
            app.__test_seed_tab("active");
            app.__test_main_window_id().context("missing main")?
        };
        ensure!((app.__test_main_window_id() == Some(owner)) != child, "wrong owner role");
        app.__test_set_frontmost_window(Some(owner));
        let state = app.frontmost_mut().context("missing owner")?;
        let panes = [state.tab_states[0].active_pane, state.tab_states[1].active_pane];
        let [sibling, active] = panes;
        ensure!(panes.iter().all(|pane| state.panes[pane].pty.is_none()), "unexpected PTY");
        state.tabs.activate(0);
        let extra = state.tabs.tabs()[1].id;
        state.tabs.close(extra);
        state.tab_states.truncate(1);
        let tab = &mut state.tab_states[0];
        ensure!(tab.tree.split(sibling, Direction::Right, active), "cannot split fixture");
        tab.active_pane = active;
        ensure!(tab.tree.leaves() == panes, "unexpected split order");
        state.cursor_pos = (-100.0, -100.0);
        ensure!(
            app.__test_attach_window_renderer(owner, Arc::clone(&window), renderer),
            "attach renderer"
        );
        // The normal tab-bar toggle refits both grids to this renderer's actual metrics.
        ensure!(app.run_action(&Action::ToggleTabBar) && !app.tab_bar_visible(), "hide tab bar");
        let state = app.frontmost().context("missing attached owner")?;
        for pane in panes {
            let parser = state.panes[&pane].parser.lock();
            ensure!(parser.grid().rows >= 12 && parser.grid().cols >= 20, "insufficient grid");
        }
        // Warm all three glyphs in the initial full frame. Leave the hidden cursor on the
        // edited row so subsequent cursor motion cannot dirty a second row.
        ensure!(
            app.__test_publish_pane_output(owner, sibling, b"\x1b[?25lMWI sibling") == [owner],
            "sibling publication"
        );
        replace_image(&mut app, owner, active, 1, [0, 0, 255, 255])?;
        ensure!(
            app.__test_publish_pane_output(owner, active, b"\x1b[?25lMWI\x1b[5;3HMMMM") == [owner],
            "active publication"
        );
        app.__test_install_local_views(owner)?;
        Ok(Self {
            app,
            window,
            owner,
            panes,
            stage: Stage::Baseline,
            size,
            scale,
            baseline: Vec::new(),
            narrow: Vec::new(),
            edit_serial: None,
            dpi_frames: None,
        })
    }

    fn redraw(&mut self, events: &ActiveEventLoop, deadline: Instant) -> Result<Step> {
        ensure!(Instant::now() < deadline, "case deadline");
        let main = MainThreadMarker::new().context("redraw off main thread")?;
        ensure!(
            !NSApplication::sharedApplication(main).isActive() && !self.window.has_focus(),
            "fixture activated"
        );
        let [sibling, active] = self.panes;
        let owner = self.owner;
        let stage = self.stage;
        let state = self.app.frontmost().context("missing owner")?;
        ensure!(
            self.app.__test_frontmost_window() == Some(owner)
                && state.tab_states[0].active_pane == active,
            "active owner changed"
        );
        let parsers = self.panes.map(|pane| Arc::clone(&state.panes[&pane].parser));
        let images = Arc::clone(&state.panes[&active].inline_images);
        let prior = publication(&self.app, owner, active)?;
        let expected = match stage {
            Stage::Baseline => (1, 1, 0),
            Stage::Narrow => (2, 3, 1),
            Stage::Forced => (2, 3, 2),
            Stage::Adopted => (3, 3, 2),
            Stage::Dispatch => return self.dispatch_busy_sibling(events, deadline),
        };
        ensure!(
            (prior.installed, prior.live, prior.observed) == expected && !prior.pending,
            "wrong starting generations: {prior:?}"
        );
        if stage == Stage::Forced {
            ensure!(
                Some(prior.serial) == self.edit_serial,
                "forced draw replaced the installed edit"
            );
        }
        let renderer = self.app.__test_window_renderer_mut(owner).context("missing renderer")?;
        check_scale(&self.window, renderer, self.scale)?;
        ensure!(
            renderer.surface_size() == self.size
                && self.window.inner_size() == PhysicalSize::new(self.size.0, self.size.1),
            "surface dimensions changed"
        );
        ensure!(renderer.__take_presented_damage().is_none(), "stale damage before draw");
        let before = renderer.frame_stats();
        let frames = renderer.successful_frame_count();
        let calls = renderer.present_call_count();
        let (send, receive) = mpsc::channel();
        let parser_probes = parsers.clone();
        renderer.__set_present_hook(Some(Box::new(move || {
            let busy_parsers = parser_probes.each_ref().map(|parser| parser.try_lock().is_none());
            // A missing observation fails the receiver. Never request a device stop.
            let _ = send.send(busy_parsers);
            false
        })));
        ensure!(
            self.app.__test_set_window_last_render(owner, Instant::now() - Duration::from_secs(1)),
            "missing pacing owner"
        );
        // Hold both parsers in layout order through presentation. Image stores must remain
        // available for the renderer's own nonblocking snapshot at draw time.
        let held = parsers.each_ref().map(|parser| parser.lock());
        let dirt = || held[1].grid().dirty_rows().collect::<Vec<_>>();
        let original = dirt();
        if matches!(stage, Stage::Narrow | Stage::Forced) {
            ensure!(
                held[1].grid().row(LIVE_ROW)[2].ch == 'I'
                    && images
                        .try_snapshot()
                        .is_some_and(|list| list.first().is_some_and(|image| image.id == 1)),
                "live text missing or image changed before adoption"
            );
            ensure!(held[1].grid().is_row_dirty(LIVE_ROW), "newer live row already cleared");
            ensure!(
                held[1].grid().is_row_dirty(EDIT_ROW) == (stage == Stage::Narrow),
                "wrong eligible dirt"
            );
        }
        let mut posts = Vec::new();
        let outcome = self.app.__test_draw_projected(owner, &mut posts)?;
        let renderer =
            self.app.__test_window_renderer_mut(owner).context("renderer disappeared")?;
        renderer.__set_present_hook(None);
        let damage = renderer.__take_presented_damage();
        let success = renderer.successful_frame_count();
        let presented = renderer.present_call_count();
        let after = renderer.frame_stats();
        ensure!(dirt() == original, "cleared live dirt inside presentation");
        match outcome {
            PresentOutcome::Presented => {
                ensure!(Instant::now() < deadline, "draw exceeded deadline")
            }
            PresentOutcome::SurfaceRetry(reason) => {
                ensure!(
                    success == frames && presented == calls && damage.is_none() && posts.is_empty(),
                    "retry credited a frame"
                );
                return Ok(Step::Retry(reason));
            }
            other => bail!("expected a real presentation, got {other:?}"),
        }
        ensure!(
            frames.checked_add(1) == Some(success) && calls.checked_add(1) == Some(presented),
            "missing or duplicate presentation"
        );
        ensure!(
            receive.try_recv()? == [true; 2] && receive.try_recv().is_err(),
            "expected both parsers busy at exactly one present hook"
        );
        ensure!(
            renderer.device_accepts_gpu_work() && renderer.last_missing_tofu().is_empty(),
            "unusable device or missing glyph"
        );
        ensure!(
            before.gpu_frames.checked_add(1) == Some(after.gpu_frames)
                && after.software_frames == 0,
            "not one GPU frame"
        );
        let damage = damage.context("no fresh presented damage")?;
        ensure!(
            damage.surface == PixelRect { x: 0, y: 0, w: self.size.0, h: self.size.1 },
            "damage surface changed"
        );
        let layout = renderer.pane_layout(active).context("missing active layout")?;
        let peer = renderer.pane_layout(sibling).context("missing sibling layout")?;
        let regions = Regions::new(layout, peer, damage.surface)?;
        ensure!(layout.id == active && peer.id == sibling, "wrong layout owners");
        if stage == Stage::Narrow {
            ensure!(
                before.partial_frames.checked_add(1) == Some(after.partial_frames)
                    && before.full_frames == after.full_frames
                    && before.partial_fallbacks == after.partial_fallbacks,
                "not one partial frame: {before:?} -> {after:?}"
            );
            regions.check_damage(damage)?;
            self.edit_serial = Some(prior.serial);
        } else {
            ensure!(
                before.full_frames.checked_add(1) == Some(after.full_frames)
                    && before.partial_frames == after.partial_frames,
                "expected one full frame"
            );
            ensure!(damage.damage == damage.surface, "full frame did not repaint the surface");
            if stage == Stage::Forced {
                ensure!(damage.first_frame, "retained key not invalidated");
            }
        }
        // A clean sibling's empty partial receipt posts no clearance. Full plans cover both grids.
        let expected_posts =
            if stage == Stage::Narrow { &self.panes[1..] } else { &self.panes[..] };
        ensure!(
            posts.len() == expected_posts.len()
                && posts.iter().map(|&(pane, _)| pane).eq(expected_posts.iter().copied()),
            "wrong clearance posts: {posts:?}"
        );
        for pane in self.panes {
            let current = publication(&self.app, owner, pane)?;
            ensure!(
                current.pending == expected_posts.contains(&pane),
                "wrong pending clearance: {current:?}"
            );
            if pane == active {
                ensure!(
                    current == Publication { observed: prior.installed, pending: true, ..prior },
                    "credited uninstalled output: {current:?}"
                );
            } else {
                ensure!(
                    (current.live, current.installed, current.observed) == (1, 1, 1),
                    "sibling generation drift"
                );
            }
        }
        drop(held);
        for (pane, ticket) in posts {
            ensure!(ticket != 0, "empty local ticket");
            self.app.__test_retire_local_clearance(owner, pane, ticket)?;
            ensure!(!publication(&self.app, owner, pane)?.pending, "clearance not consumed");
        }
        let settled = publication(&self.app, owner, active)?;
        ensure!(
            settled == Publication { observed: prior.installed, ..prior },
            "clearance adopted live output"
        );
        let dirty =
            self.app.__test_window_pane_dirty_rows(owner, active).context("missing active dirt")?;
        let keep_live = matches!(stage, Stage::Narrow | Stage::Forced);
        ensure!(
            dirty == if keep_live { vec![usize::from(LIVE_ROW)] } else { Vec::new() },
            "wrong rows after clearance: {dirty:?}"
        );
        ensure!(
            self.app
                .__test_window_pane_dirty_rows(owner, sibling)
                .is_some_and(|rows| rows.is_empty()),
            "sibling dirt not cleared"
        );
        let renderer =
            self.app.__test_window_renderer_mut(owner).context("missing readback renderer")?;
        let pixels = readback(renderer, self.size, deadline)?;
        // The interior of this opaque tile must be red until adoption and green after it.
        // A missing image followed by a newly visible one is not a valid replacement proof.
        let center = ((regions.image.y as usize + IMAGE_SIZE as usize / 2) * self.size.0 as usize
            + regions.image.x as usize
            + IMAGE_SIZE as usize / 2)
            * 4;
        let expected_bgra =
            if stage == Stage::Adopted { [0, 255, 0, 255] } else { [0, 0, 255, 255] };
        ensure!(pixels[center..center + 4] == expected_bgra, "wrong installed image color");
        println!("owner={owner:?} stage={stage:?} frame={success} damage={damage:?} publication={settled:?}");
        match stage {
            Stage::Baseline => {
                self.baseline = pixels;
                // This output changes exactly one visible row. Repeated flushes coalesce;
                // publication metadata, not a second notification, proves a fresh generation.
                ensure!(
                    self.app.__test_publish_pane_output(owner, active, b"\x1b[5;3HWWWW").is_empty(),
                    "duplicate active wake"
                );
                self.app.__test_install_local_views(owner)?;
                ensure!(
                    self.app.__test_window_pane_dirty_rows(owner, active)
                        == Some(vec![usize::from(EDIT_ROW)]),
                    "edit not confined to one row"
                );
                // Diverge only the live text. Changing draw-time media now would force full damage.
                parsers[1].lock().grid_mut().erase_cells_with(
                    LIVE_ROW,
                    2,
                    4,
                    Cell::plain('I', Color::Default, Color::Default, CellFlags::empty()),
                );
                ensure!(
                    self.app.__test_publish_pane_output(owner, active, b"\x1b[?25l").is_empty(),
                    "duplicate live wake"
                );
                self.stage = Stage::Narrow;
            }
            Stage::Narrow => {
                regions.check_edit(&self.baseline, &pixels, damage.damage)?;
                self.narrow = pixels;
                renderer.invalidate_retained_frame();
                self.stage = Stage::Forced;
            }
            Stage::Forced => {
                ensure!(
                    pixels == self.narrow,
                    "partial and forced full disagree on installed pixels"
                );
                // Replace the live tile only at adoption, after both reads of the red image.
                replace_image(&mut self.app, owner, active, 2, [0, 255, 0, 255])?;
                self.app.__test_install_local_views(owner)?;
                self.stage = Stage::Adopted;
            }
            Stage::Adopted => {
                regions.check_adoption(&self.narrow, &pixels)?;
                ensure!(Instant::now() < deadline, "case deadline after verification");
                if self.app.__test_main_window_id() != Some(owner) {
                    // Finish the independent image retry before dispatch queues local clearance.
                    self.image_store_held(deadline)?;
                }
                self.stage = Stage::Dispatch;
            }
            Stage::Dispatch => unreachable!("native dispatch uses its own presentation proof"),
        }
        Ok(Step::Next)
    }
}

// The window reports f64; the renderer stores that exact sample rounded to f32.
fn check_scale(window: &Window, renderer: &GpuRenderer, initial: f64) -> Result<()> {
    let current = window.scale_factor();
    let raster = renderer.scale_factor();
    ensure!(
        current.is_finite()
            && current > 0.0
            && current == initial
            && raster.is_finite()
            && raster > 0.0
            && raster == current as f32,
        "scale drift: initial={initial} window={current} renderer={raster}"
    );
    Ok(())
}

impl Case {
    // Isolate an unavailable active image store from the parser-only proof. Force a new
    // attempt so an unchanged retained frame cannot hide the draw-time image probe.
    fn image_store_held(&mut self, deadline: Instant) -> Result<()> {
        ensure!(Instant::now() < deadline, "image-store case deadline");
        let active = self.panes[1];
        let state = self.app.frontmost().context("missing image owner")?;
        let images = Arc::clone(&state.panes[&active].inline_images);
        let renderer =
            self.app.__test_window_renderer_mut(self.owner).context("missing renderer")?;
        check_scale(&self.window, renderer, self.scale)?;
        // Rebuild the surface, atlases and retained texture on the same usable device.
        // Change the tile without changing text: a publication-owned list would still be green.
        let prepared =
            renderer.prepare_rebind(&renderer.shared_context(), None, Default::default())?;
        ensure!(renderer.commit_rebind(prepared)?.accepts_gpu_work(), "rebind failed");
        let frames = renderer.successful_frame_count();
        let calls = renderer.present_call_count();
        let before = publication(&self.app, self.owner, active)?;
        replace_image(&mut self.app, self.owner, active, 3, [255, 0, 0, 255])?;
        ensure!(
            self.app
                .__test_set_window_last_render(self.owner, Instant::now() - Duration::from_secs(1)),
            "missing image pacing owner"
        );
        let held = images.try_lock().context("fixture image store already busy")?;
        let mut posts = Vec::new();
        let outcome = self.app.__test_draw_projected(self.owner, &mut posts);
        drop(held);
        ensure!(Instant::now() < deadline, "image-store draw exceeded deadline");
        let error = outcome.expect_err("a busy image store must defer the entire frame");
        ensure!(
            error.to_string()
                == format!(
                    "projected frame unavailable: Contended {{ pane_id: {active}, images: true }}"
                ),
            "wrong rejection: {error}"
        );
        let renderer =
            self.app.__test_window_renderer_mut(self.owner).context("missing renderer")?;
        ensure!(
            frames == renderer.successful_frame_count()
                && calls == renderer.present_call_count()
                && renderer.__take_presented_damage().is_none()
                && posts.is_empty(),
            "busy draw earned credit"
        );
        ensure!(
            publication(&self.app, self.owner, active)? == before,
            "busy draw changed publication"
        );
        // Advance the dispatch clock past the retry floor without sleeping in a native callback.
        self.app.__test_set_dispatch_clock(|| Instant::now() + Duration::from_secs(1));
        let retry = self.app.__test_draw_projected(self.owner, &mut posts)?;
        ensure!(matches!(retry, PresentOutcome::Presented), "released image retry: {retry:?}");
        let renderer =
            self.app.__test_window_renderer_mut(self.owner).context("missing renderer")?;
        ensure!(
            renderer.successful_frame_count() == frames + 1
                && renderer.present_call_count() == calls + 1,
            "expected one fresh presentation after release"
        );
        let damage = renderer.__take_presented_damage().context("missing rebind damage")?;
        ensure!(
            damage.first_frame && damage.damage == damage.surface,
            "rebind requires full damage"
        );
        let regions = Regions::new(
            renderer.pane_layout(active).context("missing active")?,
            renderer.pane_layout(self.panes[0]).context("missing sibling")?,
            damage.surface,
        )?;
        let pixels = readback(renderer, self.size, deadline)?;
        let center = ((regions.image.y as usize + IMAGE_SIZE as usize / 2) * self.size.0 as usize
            + regions.image.x as usize
            + IMAGE_SIZE as usize / 2)
            * 4;
        ensure!(pixels[center..center + 4] == [255, 0, 0, 255], "stale post-rebind tile");
        ensure!(posts.iter().map(|&(pane, _)| pane).eq(self.panes), "missing retry tickets");
        for (pane, ticket) in posts {
            self.app.__test_retire_local_clearance(self.owner, pane, ticket)?;
        }
        ensure!(publication(&self.app, self.owner, active)? == before, "retry changed text");
        Ok(())
    }
}

fn replace_image(app: &mut App, owner: WindowId, pane: u64, id: u64, color: [u8; 4]) -> Result<()> {
    let image = InlineImage {
        id,
        row: EDIT_ROW,
        col: IMAGE_COL,
        scroll_mark: 0,
        width: IMAGE_SIZE,
        height: IMAGE_SIZE,
        bgra: color.repeat((IMAGE_SIZE * IMAGE_SIZE) as usize).into(),
        kitty: None,
    };
    ensure!(app.__test_set_pane_inline_images(owner, pane, vec![image]), "missing image owner");
    Ok(())
}

// The device gate owns the copy. Mapping, bounded polling and row unpacking stay in the test.
fn readback(renderer: &mut GpuRenderer, size: (u32, u32), deadline: Instant) -> Result<Vec<u8>> {
    let copy = renderer.__copy_retained_frame().context("retained copy refused")?;
    ensure!((copy.width_px, copy.height_px) == size, "retained dimensions changed");
    let slice = copy.buffer.slice(..);
    let (send, receive) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = send.send(result);
    });
    let timeout = deadline
        .checked_duration_since(Instant::now())
        .context("readback deadline")?
        .min(MAP_LIMIT);
    let status = copy
        .device
        .poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(timeout) })
        .map_err(|error| anyhow::anyhow!("readback poll: {error}"))?;
    ensure!(status.wait_finished(), "readback poll unfinished");
    receive.try_recv().context("map callback not delivered")?.context("map callback failed")?;
    let mapped =
        slice.get_mapped_range().map_err(|error| anyhow::anyhow!("mapped range: {error}"))?;
    let pixels = unpad_readback_rows(&mapped, copy.width_px, copy.height_px, copy.padded_row_bytes);
    drop(mapped);
    copy.buffer.unmap();
    ensure!(
        pixels.len() == size.0 as usize * size.1 as usize * 4 && !pixels.is_empty(),
        "short readback"
    );
    ensure!(
        Instant::now() < deadline && renderer.device_accepts_gpu_work(),
        "readback deadline or device stop"
    );
    Ok(pixels)
}

struct Regions {
    surface: PixelRect,
    active: PixelRect,
    sibling: PixelRect,
    edit: PixelRect,
    live: PixelRect,
    image: PixelRect,
}

impl Regions {
    fn new(
        layout: PaneLayoutSnapshot,
        peer: PaneLayoutSnapshot,
        surface: PixelRect,
    ) -> Result<Self> {
        // Padding and chrome are disabled. The grid can be bottom-aligned within its pane.
        let pane = |entry: PaneLayoutSnapshot| PixelRect {
            x: entry.origin_x_logical as i32,
            y: 0,
            w: entry.w_logical as u32,
            h: surface.h,
        };
        let active = pane(layout);
        let sibling = pane(peer);
        ensure!(
            sibling.x == 0 && sibling.right() <= active.x && active.right() <= surface.right(),
            "invalid horizontal split"
        );
        let region = |row: u16, col: u16, width: f32, height: f32| PixelRect {
            x: (layout.origin_x_logical + f32::from(col) * layout.cell_w_logical).floor() as i32,
            y: (layout.origin_y_logical + f32::from(row) * layout.cell_h_logical).floor() as i32,
            w: width.ceil() as u32,
            h: height.ceil() as u32,
        };
        let text = |row| region(row, 2, 4.0 * layout.cell_w_logical, layout.cell_h_logical);
        let edit = text(EDIT_ROW);
        let live = text(LIVE_ROW);
        let image = region(EDIT_ROW, IMAGE_COL, IMAGE_SIZE as f32, IMAGE_SIZE as f32);
        for rect in [edit, live, image] {
            ensure!(rect.intersect(active) == Some(rect), "invalid sample bounds");
        }
        ensure!(
            edit.intersect(image).is_none() && live.intersect(image).is_none(),
            "overlapping probes"
        );
        Ok(Self { surface, active, sibling, edit, live, image })
    }

    fn check_damage(&self, frame: PresentedDamage) -> Result<()> {
        let damage = frame.damage;
        ensure!(
            frame.is_narrow()
                && !damage.is_empty()
                && damage.intersect(self.active) == Some(damage),
            "damage escaped the active pane: {frame:?}"
        );
        ensure!(
            damage.intersect(self.edit).is_some()
                && damage.intersect(self.live).is_none()
                && damage.h <= self.edit.h * 3,
            "damage is not a narrow edit strip: {frame:?}"
        );
        Ok(())
    }

    fn changed(&self, before: &[u8], after: &[u8], rect: PixelRect) -> bool {
        (rect.y..rect.bottom()).any(|row| {
            let start = (row as usize * self.surface.w as usize + rect.x as usize) * 4;
            let end = start + rect.w as usize * 4;
            before[start..end] != after[start..end]
        })
    }

    fn check_edit(&self, before: &[u8], after: &[u8], damage: PixelRect) -> Result<()> {
        ensure!(self.changed(before, after, self.edit), "installed text did not change");
        ensure!(!self.changed(before, after, self.sibling), "sibling pixels changed");
        ensure!(
            !self.changed(before, after, self.image) && !self.changed(before, after, self.live),
            "live state leaked into partial frame"
        );
        let (old_pixels, new_pixels) = (before.as_chunks::<4>().0, after.as_chunks::<4>().0);
        for (index, (old, new)) in old_pixels.iter().zip(new_pixels).enumerate() {
            if old != new {
                let col = (index % self.surface.w as usize) as i32;
                let row = (index / self.surface.w as usize) as i32;
                ensure!(
                    (damage.x..damage.right()).contains(&col)
                        && (damage.y..damage.bottom()).contains(&row),
                    "changed pixel outside damage"
                );
            }
        }
        Ok(())
    }

    fn check_adoption(&self, before: &[u8], after: &[u8]) -> Result<()> {
        ensure!(self.changed(before, after, self.live), "installed live text did not appear");
        ensure!(self.changed(before, after, self.image), "installed live image did not appear");
        ensure!(
            !self.changed(before, after, self.sibling) && !self.changed(before, after, self.edit),
            "adoption changed unrelated pixels"
        );
        Ok(())
    }
}
