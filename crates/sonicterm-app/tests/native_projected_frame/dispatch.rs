//! The direct projection checks cannot prove either native role actually selects that path.

use super::*;

#[path = "allocations.rs"]
mod allocations;

impl Case {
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
