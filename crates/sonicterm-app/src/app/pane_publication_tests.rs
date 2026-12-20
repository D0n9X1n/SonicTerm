use super::*;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

const VIEW: ViewKey =
    ViewKey { incarnation: 1, owner_epoch: 2, layout_epoch: 3, viewport_write: 4, style_epoch: 5 };

// Supersede a build while it is paused inside the producer, then return to the same key.
// Equality of the final key cannot authorize a publication from the first request.
#[test]
fn superseded_build_cannot_publish_across_key_aba() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    let (started, building) = crossbeam_channel::bounded(0);
    let (resume, paused) = crossbeam_channel::bounded(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            worker.service_view(
                7,
                |_| {
                    started.send_timeout((), WAIT).unwrap();
                    paused.recv_timeout(WAIT).unwrap();
                    Some("obsolete")
                },
                || panic!("notified for superseded work"),
            );
        });
        building.recv_timeout(WAIT).unwrap();
        pane.request(ViewKey { layout_epoch: 6, ..VIEW });
        pane.request(VIEW);
        resume.send_timeout((), WAIT).unwrap();
    });
    assert!(pane.take_ready(VIEW).is_none());
    worker.wakeups().try_recv().unwrap();
    worker.service_view(7, |_| Some("current"), || {});
    assert_eq!(pane.take_ready(VIEW).unwrap().payload, "current");
}

// Receiving the wake clears its slot. A request arriving before service must be seen either by
// this pass or by a retained wake; the leftover wake must not build the same replacement twice.
#[test]
fn demand_after_wake_clear_survives_and_notification_sees_the_ready_view() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    crossbeam_channel::select! {
        recv(worker.wakeups()) -> wake => wake.unwrap(),
        default => panic!("idle worker was not woken"),
    }
    let latest = ViewKey { viewport_write: 8, ..VIEW };
    pane.request(latest);
    let mut committed = None;
    worker.service_view(0, Some, || committed = pane.take_ready(latest));
    let committed = committed.unwrap();
    assert_eq!(committed.key(), latest);
    assert_eq!(committed.payload, latest);
    assert_eq!(committed.output_generation, 0);
    worker.service_view(0, |_| panic!("rebuilt an idle view"), || panic!("duplicate wake"));
    assert!(worker.wakeups().is_empty());
}

// Hiding a pane revokes in-flight work. Showing it at the same generation must still wake and build.
#[test]
fn hide_show_rejects_old_work_without_needing_new_output() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(
        9,
        |_| {
            pane.deactivate();
            Some("hidden")
        },
        || panic!("hidden view published"),
    );
    assert!(pane.take_ready(VIEW).is_none());
    worker.service_view(10, |_| panic!("built while hidden"), || unreachable!());
    pane.request(VIEW);
    worker.wakeups().try_recv().unwrap();
    worker.service_view(10, |_| Some("visible"), || {});
    let visible = pane.take_ready(VIEW).unwrap();
    pane.deactivate();
    pane.request(VIEW);
    worker.service_view(10, |_| Some("shown"), || {});
    let shown = pane.take_ready(VIEW).unwrap();
    assert!(shown.serial > visible.serial);
    assert_eq!(shown.output_generation, visible.output_generation);
    assert_eq!(visible.payload, "visible");
}

// Rebinding revokes an already ready view and closing revokes a build before notification.
#[test]
fn close_is_terminal_and_rebinding_does_not_accept_the_old_owner() {
    let (mut pane, mut worker) = PanePublication::new();
    let rebound = ViewKey { incarnation: 11, owner_epoch: 12, ..VIEW };
    pane.request(VIEW);
    worker.service_view(1, Some, || {});
    pane.request(rebound);
    assert!(pane.take_ready(VIEW).is_none());
    assert!(pane.take_ready(rebound).is_none());
    worker.service_view(
        2,
        |key| {
            assert_eq!(key, rebound);
            pane.close();
            Some(key)
        },
        || panic!("closed pane notified"),
    );
    pane.request(VIEW);
    worker.service_view(3, |_| panic!("closed pane rebuilt"), || unreachable!());
    assert!(pane.take_ready(VIEW).is_none());
    assert!(pane.take_ready(rebound).is_none());
}

// Output cannot evict the ready view or build behind its back. Returning its credit wakes an idle
// producer so the trailing complete batch is not stranded even if no more bytes arrive.
#[test]
fn continuous_flood_rearms_once_on_credit_return() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(1, |_| Some(1), || {});
    for generation in 2..=100 {
        worker.service_view(generation, |_| panic!("no build credit"), || unreachable!());
    }
    assert!(worker.wakeups().is_empty());
    let committed = pane.take_ready(VIEW).unwrap();
    assert_eq!(committed.output_generation, 1);
    worker.wakeups().try_recv().unwrap();
    worker.service_view(100, |_| Some(100), || {});
    let latest = pane.take_ready(VIEW).unwrap();
    assert_eq!(latest.output_generation, 100);
    assert!(latest.serial > committed.serial);
    assert_eq!(committed.payload, 1);
}

// Repeated redraws for the same view do not starve an in-flight build, nor can a late consumer
// for a different viewport steal the newly ready view.
#[test]
fn identical_demand_coalesces_and_a_wrong_key_cannot_consume() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(
        12,
        |key| {
            pane.request(key);
            Some("complete")
        },
        || {},
    );
    assert!(pane.take_ready(ViewKey { viewport_write: 9, ..VIEW }).is_none());
    assert_eq!(pane.take_ready(VIEW).unwrap().payload, "complete");
}

// Neither the committed nor the pending payload may survive revocation in the mailbox.
// Only weak witnesses remain outside it, so a zero count proves immediate release.
#[test]
fn deactivation_and_close_release_both_payloads_immediately() {
    for close in [false, true] {
        let (mut pane, mut worker) = PanePublication::new();
        let first = Arc::new(1);
        let second = Arc::new(2);
        let committed = Arc::downgrade(&first);
        let ready = Arc::downgrade(&second);
        pane.request(VIEW);
        worker.service_view(1, |_| Some(first), || {});
        drop(pane.take_ready(VIEW).unwrap());
        worker.service_view(2, |_| Some(second), || {});
        assert_eq!((committed.strong_count(), ready.strong_count()), (1, 1));
        if close {
            pane.close();
        } else {
            pane.deactivate();
        }
        assert_eq!((committed.strong_count(), ready.strong_count()), (0, 0));
        assert!(pane.committed(VIEW).is_none());
        assert!(pane.take_ready(VIEW).is_none());
    }
}

// Redraws for an already ready request must leave its credit occupied and its worker asleep.
#[test]
fn repeating_ready_demand_neither_wakes_nor_replaces() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(1, Some, || {});
    let ready = pane.shared.ready.load_full().unwrap();
    assert!(worker.wakeups().is_empty());
    pane.request(VIEW);
    assert!(worker.wakeups().is_empty());
    assert!(Arc::ptr_eq(&ready, &pane.take_ready(VIEW).unwrap()));
}

// The frame adapter can reuse its committed Arc without consulting the producer. It must not
// reuse it after an owner change, even if the binding later returns to the same numeric key.
#[test]
fn committed_view_is_reusable_only_for_the_current_owner() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(1, Some, || {});
    let first = pane.take_ready(VIEW).unwrap();
    worker.service_view(2, Some, || {});
    assert!(Arc::ptr_eq(&first, pane.committed(VIEW).unwrap()));
    let rebound = ViewKey { owner_epoch: 3, ..VIEW };
    assert!(pane.committed(rebound).is_none());
    pane.request(rebound);
    pane.request(VIEW);
    assert!(pane.committed(VIEW).is_none());
    assert!(pane.take_ready(VIEW).is_none());
}

// Staging a viewport or geometry must retain the exact old projection until the UI can advance
// the geometry and matching publication together. A pending replacement is not a commit.
#[test]
fn staged_geometry_keeps_the_old_projection_until_the_replacement_is_taken() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(5, Some, || {});
    let committed = pane.take_ready(VIEW).unwrap();
    let scrolled = ViewKey { viewport_write: 7, ..VIEW };
    pane.request(scrolled);
    assert!(pane.take_ready(scrolled).is_none());
    assert!(Arc::ptr_eq(&committed, pane.committed(VIEW).unwrap()));
    worker.service_view(5, Some, || {});
    let resized = ViewKey { layout_epoch: 8, ..scrolled };
    pane.request(resized);
    assert!(pane.take_ready(scrolled).is_none());
    assert!(pane.committed(resized).is_none());
    assert!(Arc::ptr_eq(&committed, pane.committed(VIEW).unwrap()));
    worker.service_view(5, Some, || {});
    assert!(Arc::ptr_eq(&committed, pane.committed(VIEW).unwrap()));
    let replacement = pane.take_ready(resized).unwrap();
    assert_eq!(replacement.payload, resized);
    assert!(pane.committed(VIEW).is_none());
    assert!(Arc::ptr_eq(&replacement, pane.committed(resized).unwrap()));
    pane.request(ViewKey { incarnation: 8, ..resized });
    assert!(pane.committed(resized).is_none());
}

// A stale take must not clear the replacement another service installed at the same key.
#[test]
fn stale_take_cannot_clear_a_newer_arc() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(1, |_| Some("first"), || {});
    let old = pane.take_ready(VIEW).unwrap();
    worker.service_view(2, |_| Some("second"), || {});
    assert!(!pane.shared.remove_exact(&old));
    assert_eq!(pane.take_ready(VIEW).unwrap().payload, "second");
}

// A late service call for an older batch cannot give stale output a fresh publication serial.
#[test]
fn old_output_cannot_regress_a_published_generation() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(5, Some, || {});
    let committed = pane.take_ready(VIEW).unwrap();
    worker.service_view(4, |_| panic!("regressed the grid"), || unreachable!());
    assert!(pane.take_ready(VIEW).is_none());
    assert_eq!(committed.key(), VIEW);
    assert_eq!(committed.output_generation, 5);
}

// A build without a complete batch is not a replacement or a reason to wake the UI.
#[test]
fn incomplete_payload_is_not_published() {
    let (mut pane, mut worker) = PanePublication::new();
    pane.request(VIEW);
    worker.service_view(3, |_| None, || panic!("published a prefix"));
    assert!(pane.take_ready(VIEW).is_none());
    worker.service_view(4, |_| Some("complete"), || {});
    assert_eq!(pane.take_ready(VIEW).unwrap().payload, "complete");
}

// A failed final capture leaves demand pending without spinning. The resource's release can
// race the failing capture or arrive afterwards; either way the same generation gets another pass.
#[test]
fn release_rearms_failed_capture_without_another_pty_byte() {
    for racing in [false, true] {
        let (mut pane, mut worker) = PanePublication::new();
        let released = worker.retry_waker();
        pane.request(VIEW);
        worker.service_view(
            7,
            |_| {
                if racing {
                    released();
                }
                None
            },
            || panic!("published a partial capture"),
        );
        assert_eq!(worker.wakeups().len(), usize::from(racing));
        released();
        released();
        worker.wakeups().try_recv().unwrap();
        assert!(worker.wakeups().is_empty());
        worker.service_view(7, |_| Some("complete"), || {});
        let view = pane.take_ready(VIEW).unwrap();
        assert_eq!(view.output_generation, 7);
        assert_eq!(view.payload, "complete");
    }
}

// Each pane has one wake and one ready slot independent of the rate or number of other panes.
#[test]
fn thirty_two_idle_panes_coalesce_to_one_request_and_one_replacement_each() {
    let mut panes: Vec<_> = (0..32).map(|_| PanePublication::new()).collect();
    for (pane, worker) in &mut panes {
        assert_eq!(worker.wakeups().capacity(), Some(1));
        assert!(worker.wakeups().is_empty());
        for style_epoch in 1..=64 {
            pane.request(ViewKey { style_epoch, ..VIEW });
        }
        assert_eq!(worker.wakeups().len(), 1);
        worker.service_view(0, Some, || {});
        worker.service_view(1, |_| panic!("built a second replacement"), || unreachable!());
    }
    let latest = ViewKey { style_epoch: 64, ..VIEW };
    for (pane, _) in &mut panes {
        assert_eq!(pane.take_ready(latest).unwrap().payload, latest);
        assert!(pane.take_ready(latest).is_none());
    }
}
