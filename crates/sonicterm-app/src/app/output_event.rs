//! The one service path behind both output events: an explicit window request and a pane's
//! flushed output.

use super::{redraw::RedrawCause, *};

/// An output event the event loop services; both `do_user_event` output arms build one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputEvent {
    /// A VT worker flushed output for `pane_id`, whose target was `window_id` when it sent.
    Pane {
        /// The redraw target the worker read.
        window_id: WindowId,
        /// The pane whose output was flushed.
        pane_id: u64,
    },
    /// A harness or test asked for a frame of this window, whatever its output state.
    Explicit(WindowId),
}

impl App {
    /// A future frame already armed for this owner can carry another ordinary flush.
    /// Verify the live deadline too: a monitor, IME or pacing change can stale the saved one.
    fn has_streaming_wake(&self, owner: WindowId, pane_id: u64, now: Instant) -> bool {
        use super::display_link::PacingMode;
        use super::spawn_pane::{published_resets, read_published_sync};

        let window = &self.registry.windows[&owner];
        let state = &window.redraw;
        if !state.streaming_output_only()
            || !window.frame_deadlines_allowed()
            || window.sync_frame_forced()
            || window.retry_not_before.is_some()
        {
            // When: streaming_output_only is false or the window is suppressed, forced or retrying,
            // admission must handle the request itself.
            return false;
        }
        let software = self.software_render_degrade;
        let live = match state.pacing {
            Some(PacingMode::Timer) => true,
            Some(PacingMode::Link) => {
                !software
                    && window.display_link.source.is_some()
                    && state.link_live.is_some()
                    && state.link_live == window.display_link.native_generation
            }
            None => false,
        };
        if !live {
            // When: pacing lost its live source, a stale timer entry cannot stand in for a request.
            return false;
        }
        let pane = &window.panes[&pane_id];
        let sync = read_published_sync(&pane.sync_word, &pane.sync_deadline_word);
        if sync.set || sync.resets != published_resets(pane.presented_sync_resets) {
            // When: sync is open or a reset has not presented, admission must recheck the update.
            return false;
        }
        let period =
            effective_frame_period(software, window.ime.is_composing(), state.monitor_period);
        let deadline = window.frame_deadline(period, software);
        deadline > now
            && self.redraw_due.iter().any(|work| {
                work.owner == Some(owner)
                    && work.cause == redraw::DueCause::Frame
                    && work.deadline == deadline
            })
    }

    /// Service one output event; both output arms of `do_user_event` call only this.
    ///
    /// `Explicit` counts the request, arms the Windows foreground probe, runs command
    /// maintenance and requests an `Output` frame unconditionally. `Pane` acknowledges the pane's
    /// token first, then does the same counting, arming and maintenance for the window that owns
    /// the pane now. A ready view is adopted before pacing. New output requests `Output`,
    /// changed command chrome requests `Chrome`, and a view alone requests `Expose`.
    /// A pane no window holds (retired, or its window closed) is a stale event and is ignored.
    // Ordering: output_outstanding swaps AcqRel with the worker's swap, so later generation
    // reads in visible_output_advanced include every batch whose flush was suppressed.
    pub(super) fn service_output_event(
        &mut self,
        event: OutputEvent,
        at: impl Into<Option<Instant>>,
    ) {
        let clock = self.dispatch_clock;
        let sample = || at.into().unwrap_or_else(clock);
        match event {
            OutputEvent::Explicit(window_id) => {
                let now = sample();
                self.note_user_request_redraw(window_id);
                #[cfg(windows)]
                self.arm_foreground_probe_after_output(now);
                self.output_redraw_notification(window_id, now);
            }
            OutputEvent::Pane { window_id, pane_id } => {
                // When: a worker flushed pane_id, acknowledge it and filter the frame request.
                let Some(owner) = self.registry.window_of_pane(pane_id) else {
                    // When: no window holds pane_id, it retired after its worker read the target.
                    return;
                };
                // Acknowledge before any check, so a flush after this point sends a fresh event.
                self.registry.windows[&owner].panes[&pane_id]
                    .output_outstanding
                    .swap(false, Ordering::AcqRel);
                // A quiet sync timeout can share this token right up to the swap. An earlier
                // sample could keep the ready slot held after the worker's only wake.
                let now = sample();
                #[cfg(test)]
                run_after_acknowledge_hook();
                self.note_user_request_redraw(window_id);
                #[cfg(windows)]
                self.arm_foreground_probe_after_output(now);
                let mut chrome = self.command_maintenance(owner, now);
                chrome |= self.mark_bell(owner, pane_id);
                let window = self.registry.windows.get_mut(&owner).expect("current pane owner");
                // A superseding gesture or command can have withdrawn the ready slot already.
                window.validate_thumb();
                // The token swap covers suppressed publications. Return ready credit even if
                // visible output already advanced or an armed streaming wake will carry the frame.
                let adopted = !window.hidden
                    && !window.redraw.native_occluded
                    && !window.redraw.backend_occluded
                    && window.panes[&pane_id].publication.has_ready()
                    && window.tab_states.get(window.tabs.active_index()).is_some_and(|tab| {
                        tab.tree.zoomed_pane_id().map_or_else(
                            || tab.tree.contains_pane(pane_id),
                            |zoomed| zoomed == pane_id,
                        )
                    })
                    && window.adopt_pane_view_at(pane_id, now);
                // The watched pane is loaded explicitly first, so `any` below sees at least its generation.
                let watched = window.watched_observation();
                let visible = window.visible_output_advanced();
                // Only the Output request is the check's outcome; a chrome-only request leaves it `None`.
                let mut outcome = OutputCheckOutcomeV1::None;
                if visible
                    && !chrome
                    && owner == window_id
                    && self.has_streaming_wake(owner, pane_id, now)
                {
                    // The armed wake owns the next request. Mark the newer generation without
                    // sliding that deadline or reporting a native ask to the echo timeline.
                    self.mark_window_redraw(owner, RedrawCause::Output);
                } else if visible {
                    // When: visible output lacks a shareable wake, request it on the pane's current owner.
                    outcome = self.request_owner_redraw(owner, RedrawCause::Output);
                } else if chrome {
                    // When: chrome changed without output, its frame can also show an adopted view.
                    self.request_owner_redraw(owner, RedrawCause::Chrome);
                } else if adopted {
                    // When: adopted alone, repaint the new projection without crediting a PTY echo.
                    self.request_owner_redraw(owner, RedrawCause::Expose);
                }
                if let Some(window) = self.registry.windows.get_mut(&owner) {
                    window.redraw.timeline.note_output_service(pane_id, watched, outcome);
                }
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only pause point between a pane event's acknowledgement and its generation check.
    static AFTER_ACKNOWLEDGE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only: run `hook` once, on this thread, at the next pane event's pause point.
#[cfg(test)]
fn pause_after_acknowledge(hook: impl FnOnce() + 'static) {
    AFTER_ACKNOWLEDGE.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

/// Test-only: run and clear the pause-point hook, if one is set.
#[cfg(test)]
fn run_after_acknowledge_hook() {
    let hook = AFTER_ACKNOWLEDGE.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: the windows a ring asked the system to point out, in order.
    static ATTENTION_REQUESTS: std::cell::RefCell<Vec<WindowId>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

impl App {
    /// Give the bells `pane_id` rang since its output was last serviced their signs. A window
    /// without focus asks the system for attention, once until it gets focus. The pane's tab, when
    /// it is not the active one, draws a bell in every configuration, and is marked as an alert
    /// where those are listed. Service never acknowledges, so both stay until a visit. Returns
    /// whether the tab bar changed.
    // Ordering: bells is Relaxed; it is compared only with this pane's own earlier readings.
    fn mark_bell(&mut self, owner: WindowId, pane_id: u64) -> bool {
        let frontmost = self.registry.frontmost_window;
        // The Dock belongs to the whole app, and AppKit ignores a request while any of its windows
        // has focus, so there the request waits for a ring after the app loses it.
        let attended =
            frontmost == Some(owner) || (cfg!(target_os = "macos") && frontmost.is_some());
        let Some(window) = self.registry.windows.get_mut(&owner) else {
            // When: no window has owner, there is no tab to mark.
            return false;
        };
        let Some(pane) = window.panes.get_mut(&pane_id) else {
            // When: the window no longer holds pane_id, nothing rang there.
            return false;
        };
        let bells = pane.bells.load(Ordering::Relaxed);
        let unvisited = bells > pane.acked_bells;
        let rang = bells > std::mem::replace(&mut pane.heard_bells, bells);
        if rang && !attended && !std::mem::replace(&mut window.attention_asked, true) {
            // The first ring since the window lost focus asks; a program that rings in a loop
            // would otherwise keep the Dock or taskbar moving.
            #[cfg(test)]
            ATTENTION_REQUESTS.with(|requests| requests.borrow_mut().push(owner));
            if let Some(native) = window.window.as_ref() {
                native
                    .request_user_attention(Some(winit::window::UserAttentionType::Informational));
            }
        }
        if !unvisited {
            // When: unvisited is false, a visit to the tab already covers every ring.
            return false;
        }
        let Some(tab_idx) =
            window.tab_states.iter().position(|tab| tab.tree.contains_pane(pane_id))
        else {
            // When: no tab holds pane_id, it is between tabs.
            return false;
        };
        let listed = window.alert_settings.is_some_and(|settings| settings.bell);
        let marked = listed && window.tabs.mark(tab_idx, |marks| marks.bell = true);
        window.tabs.ring(tab_idx) || marked
    }

    /// Acknowledge every tab each window activated or left since the last call: its panes' bells
    /// and pending command ends count as seen, so a visit never leaves a mark behind and a ring the
    /// user saw is never replayed. A log that overflowed acknowledges the whole window.
    // Ordering: bells is Relaxed; an acknowledgement is compared only with the same pane's count.
    pub(super) fn acknowledge_tab_activations(&mut self) {
        let counts_selection = self.counts_selection();
        let Self {
            registry: crate::app::WindowRegistry { windows, .. },
            config,
            dispatch_redraws,
            ..
        } = self;
        for (owner, window) in windows.iter_mut() {
            let log = window.tabs.take_activation_log();
            if window.redraw.overlay_dirty
                || window.redraw.overlay_counts_selection != counts_selection
                || !log.entries.is_empty()
                || log.overflowed
            {
                // Focus can move within a split without changing the active tab. A local
                // replacement has no worker event to restart a frame skipped for missing text.
                window.redraw.overlay_dirty = false;
                window.redraw.overlay_counts_selection = counts_selection;
                window.request_active_overlay(window.redraw.selection_epoch, counts_selection);
                if window.adopt_display_changes() && window.frame_deadlines_allowed() {
                    dispatch_redraws.request(*owner, window);
                }
            }
            if log.entries.is_empty() && !log.overflowed {
                // When: the log is empty, nothing was activated or left.
                continue;
            }
            let indices: Vec<usize> = if log.overflowed {
                (0..window.tab_states.len()).collect()
            } else {
                // When: the log is complete, only the tabs it names are acknowledged.
                log.entries
                    .iter()
                    .flat_map(|(before, after)| [*before, *after])
                    .flatten()
                    .filter_map(|tab_id| window.tabs.index_of(tab_id))
                    .collect()
            };
            for tab_idx in indices {
                let Some(leaves) = window.tab_states.get(tab_idx).map(|tab| tab.tree.leaves())
                else {
                    // When: tab_idx names no tab state, it closed after the log entry.
                    continue;
                };
                for pane_id in leaves {
                    if let Some(pane) = window.panes.get_mut(&pane_id) {
                        pane.acked_bells = pane.bells.load(Ordering::Relaxed);
                    }
                }
                // Command ends queued before the visit are drained as seen, never as marks.
                let _ = super::poll_command_events_for_tab_state(
                    &mut window.panes,
                    &mut window.tab_states,
                    &mut window.tabs,
                    config,
                    tab_idx,
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "output_event_bell_tests.rs"]
mod output_event_bell_tests;
#[cfg(test)]
#[path = "output_event_tests.rs"]
mod output_event_tests;
