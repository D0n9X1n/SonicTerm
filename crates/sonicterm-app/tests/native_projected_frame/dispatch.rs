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
        Ok(Step::Done)
    }
}
