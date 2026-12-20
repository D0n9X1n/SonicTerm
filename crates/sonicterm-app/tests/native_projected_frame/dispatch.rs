//! The direct projection checks cannot prove either native role actually selects that path.

use super::*;

#[path = "allocations.rs"]
mod allocations;

// Sample only after the failed dispatch so diagnosis cannot delay its first acquire.
fn dpi_failure(app: &mut App, owner: WindowId, panes: [u64; 2]) -> String {
    let snapshot = app.frame_counters_snapshot().expect("counting dispatch");
    let (_, record) = snapshot.windows.iter().find(|(id, _)| *id == owner).expect("owner");
    let counts = [
        "redraw_requested",
        "attempts",
        "snapshot_collections",
        "snapshot_pending",
        "snapshot_image_misses",
        "presented",
        "cached",
        "settled",
        "retry",
        "surface_retry",
        "stopped",
        "failed",
        "defer_timeout",
        "defer_contention",
        "defer_sync",
        "defer_streaming",
    ]
    .map(|name| (name, record.count(name)));
    let views = panes.map(|pane| (pane, app.__test_projected_publication(owner, pane)));
    let blockers = app.__test_window_release_blockers(owner);
    let renderer = app.__test_window_renderer_mut(owner).unwrap();
    format!(
        "{counts:?} {blockers} views={views:?} presents={} usable={} size={:?}",
        renderer.present_call_count(),
        renderer.device_accepts_gpu_work(),
        renderer.surface_size()
    )
}

impl Case {
    // Dispatch both transitions with the same live native writer. Keep the window's
    // actual size unchanged after the callback, independent of the synthetic scale.
    pub(super) fn stage_idle_dpi(
        &mut self,
        events: &ActiveEventLoop,
        mut writer: winit::event::InnerSizeWriter,
    ) -> Result<()> {
        use crate::projected_idle_resize::requests;
        let owner = self.owner;
        let pane = self.panes[1];
        let app = &mut self.app;
        let dispatch =
            |app: &mut App, event| ApplicationHandler::window_event(app, events, owner, event);
        let actual = self.window.inner_size();
        let scale = self.scale;
        let geometry = |app: &mut App| {
            let grid = app.__test_child_pane_grid_size(owner, pane).unwrap();
            let renderer = app.__test_window_renderer_mut(owner).unwrap();
            (renderer.surface_size(), grid, renderer.scale_factor())
        };
        let initial = geometry(app);
        let before = requests(app, owner);
        dispatch(app, WindowEvent::Occluded(true));
        dispatch(
            app,
            WindowEvent::ScaleFactorChanged {
                scale_factor: 1.0,
                inner_size_writer: writer.clone(),
            },
        );
        let covered = geometry(app);
        let covered_asks = requests(app, owner) - before;
        ensure!(
            covered.2 == 1.0 && covered.0 != initial.0,
            "covered DPI did not refit: {covered:?}"
        );
        dispatch(app, WindowEvent::Occluded(false));
        let revealed = requests(app, owner);
        ensure!(revealed == before + covered_asks + 1, "missing covered reveal");
        dispatch(app, WindowEvent::Resized(PhysicalSize::new(0, 0)));
        dispatch(
            app,
            WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
                inner_size_writer: writer.clone(),
            },
        );
        // Only the initial winit event owns this writer; never resize the physical test window.
        writer.request_inner_size(actual)?;
        let minimized = geometry(app);
        let minimized_asks = requests(app, owner) - revealed;
        ensure!(covered_asks == 0 && minimized_asks == 0 && minimized == covered,
            "{owner:?}: covered asks={covered_asks}, minimized asks={minimized_asks}, {covered:?} -> {minimized:?}");
        dispatch(app, WindowEvent::Resized(actual));
        ensure!(geometry(app) == initial, "{owner:?}: restore lost DPI or grid geometry");
        ensure!(requests(app, owner) == revealed + 1, "{owner:?}: expected one restore request");
        self.dpi_frames = Some(app.__test_window_successful_frames(owner).unwrap());
        Ok(())
    }

    // Forward the first real redraw. Only a backend cover with an actual probe deadline
    // can postpone the presentation, and the first redraw after availability must succeed.
    pub(super) fn present_idle_dpi(
        &mut self,
        events: &ActiveEventLoop,
        retried: bool,
    ) -> Result<Step> {
        use crate::projected_idle_resize::requests;
        let owner = self.owner;
        let app = &mut self.app;
        let frames = self.dpi_frames.context("DPI restore not staged")?;
        ensure!(app.__test_window_successful_frames(owner) == Some(frames), "unexpected DPI draw");
        if !retried {
            ensure!(
                app.__test_set_window_last_render(owner, Instant::now() - Duration::from_secs(1)),
                "missing owner"
            );
        }
        let before = requests(app, owner);
        ApplicationHandler::window_event(app, events, owner, WindowEvent::RedrawRequested);
        if !retried && app.__test_window_successful_frames(owner) == Some(frames) {
            if let Some(at) = app.__test_refresh_surface_probe(owner) {
                let snapshot = app.frame_counters_snapshot().context("missing counters")?;
                let (_, counts) =
                    snapshot.windows.iter().find(|(id, _)| *id == owner).context("owner")?;
                ensure!(
                    counts.count("surface_retry") == Some(1)
                        && counts.count("attempts") == Some(1)
                        && app.__test_window_pending_receipts(owner) == Some(0)
                        && self
                            .panes
                            .iter()
                            .all(|pane| app.__test_projected_publication(owner, *pane).is_none())
                        && requests(app, owner) == before,
                    "{owner:?}: occlusion consumed a receipt or requested a frame"
                );
                eprintln!("{owner:?}: backend occluded; surface_probe={at:?}");
                return Ok(Step::Probe(at));
            }
        }
        ensure!(
            app.__test_window_successful_frames(owner) == Some(frames + 1),
            "{owner:?}: first available DPI restore did not present: {}",
            dpi_failure(app, owner, self.panes)
        );
        Ok(Step::Done)
    }

    // A still-covered surface may only rearm its slow probe. The first available
    // probe must reinstall both views and issue exactly one owner-local request.
    pub(super) fn service_dpi_probe(&mut self) -> Result<Option<Instant>> {
        use crate::projected_idle_resize::requests;
        let owner = self.owner;
        let app = &mut self.app;
        let before = requests(app, owner);
        let now = Instant::now();
        let next = app.__test_refresh_surface_probe(owner);
        let asks = requests(app, owner) - before;
        ensure!(
            app.__test_window_successful_frames(owner) == self.dpi_frames
                && app.__test_window_pending_receipts(owner) == Some(0),
            "probe presented or acknowledged"
        );
        if let Some(at) = next {
            ensure!(at > now && asks == 0, "{owner:?}: invalid probe rearm");
        } else {
            ensure!(
                asks == 1,
                "{owner:?}: probe issued {asks} requests: {}",
                dpi_failure(app, owner, self.panes)
            );
            for pane in self.panes {
                let view = publication(app, owner, pane)?;
                ensure!(
                    view.installed == view.live && view.observed == 0,
                    "premature settlement: {view:?}"
                );
            }
            eprintln!("{owner:?}: surface available; probe requests={asks}");
        }
        Ok(next)
    }

    // Use the real App event entry on both owners. A live parser on the left is busy, while
    // the second leaf has a new installed row. The present hook must witness that same hold.
    pub(super) fn dispatch_busy_sibling(
        &mut self,
        events: &ActiveEventLoop,
        deadline: Instant,
    ) -> Result<Step> {
        let [sibling, active] = self.panes;
        let owner = self.owner;
        let renderer = self.app.__test_window_renderer_mut(owner).context("missing renderer")?;
        check_scale(&self.window, renderer, self.scale)?;
        ensure!(
            renderer.surface_size() == self.size
                && self.window.inner_size() == PhysicalSize::new(self.size.0, self.size.1),
            "native dispatch resized"
        );
        let before = readback(renderer, self.size, deadline)?;
        let frames = renderer.successful_frame_count();
        let calls = renderer.present_call_count();
        ensure!(renderer.__take_presented_damage().is_none(), "stale dispatch damage");
        ensure!(
            self.app.__test_publish_pane_output(owner, active, b"\x1b[5;3HMMMM").is_empty(),
            "duplicate wake"
        );
        self.app.__test_install_local_views(owner)?;
        let installed = publication(&self.app, owner, active)?;
        ensure!(
            (installed.installed, installed.live, installed.observed) == (4, 4, 3)
                && !installed.pending,
            "bad dispatch baseline: {installed:?}"
        );
        let peer = publication(&self.app, owner, sibling)?;
        let parser =
            Arc::clone(&self.app.frontmost().context("missing owner")?.panes[&sibling].parser);
        let probe = Arc::clone(&parser);
        let (send, receive) = mpsc::channel();
        ensure!(
            self.app.__test_set_window_present_hook(
                owner,
                Some(Box::new(move || {
                    let _ = send.send(probe.try_lock().is_none());
                    false
                }))
            ),
            "missing present hook"
        );
        ensure!(
            self.app.__test_set_window_last_render(owner, Instant::now() - Duration::from_secs(1)),
            "missing dispatch clock"
        );
        let held = parser.lock();
        ApplicationHandler::window_event(
            &mut self.app,
            events,
            owner,
            WindowEvent::RedrawRequested,
        );
        drop(held);
        ensure!(self.app.__test_set_window_present_hook(owner, None), "lost renderer");
        ensure!(Instant::now() < deadline, "native dispatch deadline");
        ensure!(
            receive.try_recv().context("busy sibling prevented native presentation")?
                && receive.try_recv().is_err(),
            "expected one presentation with the sibling busy"
        );
        let renderer =
            self.app.__test_window_renderer_mut(owner).context("missing dispatch renderer")?;
        ensure!(
            frames.checked_add(1) == Some(renderer.successful_frame_count())
                && calls.checked_add(1) == Some(renderer.present_call_count()),
            "native draw did not present once"
        );
        let damage = renderer.__take_presented_damage().context("no native dispatch damage")?;
        let regions = Regions::new(
            renderer.pane_layout(active).context("active layout")?,
            renderer.pane_layout(sibling).context("sibling layout")?,
            damage.surface,
        )?;
        regions.check_damage(damage)?;
        let pixels = readback(renderer, self.size, deadline)?;
        regions.check_edit(&before, &pixels, damage.damage)?;
        let after = publication(&self.app, owner, active)?;
        ensure!(
            after == Publication { observed: installed.installed, pending: true, ..installed },
            "native receipt missing or serviced inside redraw: {after:?}"
        );
        ensure!(publication(&self.app, owner, sibling)? == peer, "unrelated sibling changed");
        if std::env::var_os("SONICTERM_TEST_FRAME_ALLOCATIONS").as_deref() == Some("1".as_ref()) {
            self.frame_allocations(deadline)?;
        }
        if std::env::var_os("SONICTERM_TEST_VERTEX_WORK").as_deref() == Some("1".as_ref()) {
            self.retained_vertex_work(deadline)?;
        }
        // Resize only after the retained-pixel comparisons have finished at their fixed size.
        crate::projected_idle_resize::check(&mut self.app, events, owner, active);
        Ok(Step::Done)
    }

    // Force a complete replay of each changed scene on the same surface, then compare
    // every pixel. The second full replay has identical geometry but no retained frame key.
    fn retained_vertex_work(&mut self, deadline: Instant) -> Result<()> {
        let owner = self.owner;
        let active = self.panes[1];
        let child = self.app.__test_main_window_id() != Some(owner);
        for pane in self.panes {
            self.app.__test_service_local_receipt(pane);
            ensure!(!publication(&self.app, owner, pane)?.pending, "dispatch still pending");
        }
        ensure!(self.app.__test_set_pane_inline_images(owner, active, Vec::new()), "media");
        let mut previous = Vec::new();
        let mut writes = Vec::new();
        for stage in ["seed", "unchanged", "edit", "scroll", "resize", "theme"] {
            match stage {
                "seed" => {
                    self.app.__test_publish_pane_output(owner, active, b"\x1b[5;3HWWWW");
                }
                "edit" => {
                    self.app.__test_publish_pane_output(owner, active, b"\x1b[5;3HMMMM");
                }
                "scroll" => {
                    self.app.__test_publish_pane_output(owner, active, b"\x1b[1S");
                }
                "resize" => {
                    let prior =
                        self.app.__test_child_pane_grid_size(owner, active).context("size")?;
                    ensure!(
                        self.app.__test_invoke_resize_active_split_in_child(owner, Direction::Left),
                        "split resize"
                    );
                    ensure!(
                        self.app.__test_child_pane_grid_size(owner, active).context("new size")?
                            != prior,
                        "unchanged split"
                    );
                }
                "theme" => {
                    let mut theme = Theme::default();
                    theme.colors.foreground.0 = "#00ff75".to_owned();
                    theme.colors.background.0 = "#220033".to_owned();
                    self.app.__test_install_projected_theme(theme);
                }
                _ => {}
            }
            self.app.__test_install_local_views(owner)?;
            let mut expected = Vec::new();
            for pass in 0..3 {
                ensure!(Instant::now() < deadline, "geometry deadline");
                ensure!(
                    self.app.__test_set_window_last_render(
                        owner,
                        Instant::now() - Duration::from_secs(1)
                    ),
                    "missing pacing owner"
                );
                let renderer = self.app.__test_window_renderer_mut(owner).context("renderer")?;
                if pass != 0 {
                    renderer.invalidate_retained_frame();
                }
                let before = renderer.frame_stats();
                let calls = renderer.present_call_count();
                let mut posts = Vec::new();
                let outcome = self.app.__test_draw_projected(owner, &mut posts)?;
                let renderer = self.app.__test_window_renderer_mut(owner).context("renderer")?;
                let after = renderer.frame_stats();
                let bytes = after.vertex_bytes - before.vertex_bytes;
                let presents = renderer.present_call_count() - calls;
                let pixels = readback(renderer, self.size, deadline)?;
                if stage == "unchanged" && pass == 0 {
                    ensure!(
                        matches!(
                            outcome,
                            PresentOutcome::Skipped(
                                sonicterm_gpu::core::SkipReason::Unchanged
                                    | sonicterm_gpu::core::SkipReason::Noop
                            )
                        ),
                        "idle {outcome:?}"
                    );
                    ensure!(
                        bytes == 0 && presents == 0 && posts.is_empty() && pixels == previous,
                        "idle wrote geometry or changed pixels"
                    );
                } else {
                    ensure!(
                        matches!(outcome, PresentOutcome::Presented) && presents == 1,
                        "{stage} pass={pass} {outcome:?}"
                    );
                }
                if pass == 0 {
                    ensure!(
                        stage == "unchanged" || pixels != previous,
                        "{stage} had no visible effect"
                    );
                    expected = pixels;
                } else {
                    ensure!(
                        pixels == expected && after.full_frames == before.full_frames + 1,
                        "{stage} full replay mismatch"
                    );
                }
                for (pane, ticket) in posts {
                    self.app.__test_retire_local_clearance(owner, pane, ticket)?;
                }
                writes.push((stage, pass, bytes, presents));
            }
            previous = expected;
        }
        println!(
            "retained_vertex_work child={child} (stage, pass, vertex bytes, presents)={writes:?}"
        );
        ensure!(
            writes.iter().all(|&(_, pass, bytes, _)| pass != 2 || bytes == 0),
            "identical full replay uploaded geometry"
        );
        Ok(())
    }
}
