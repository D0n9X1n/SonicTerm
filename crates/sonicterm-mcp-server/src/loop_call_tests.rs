//! Pins what a client is told when its request and its deadline meet: `revoked` only for a request
//! that never runs, the real result when the loop is merely late, and `outcome_unknown` otherwise.

use std::sync::mpsc::sync_channel;

use super::*;

/// The refusal's code, or `None` for any other reply.
fn code(reply: &LoopReply) -> Option<&'static str> {
    match reply {
        LoopReply::Refused(code, _) => Some(code),
        _ => None,
    }
}

/// A request given up before the loop reaches it is `revoked`, and the loop then cannot start it.
#[test]
fn a_request_cancelled_first_never_runs() {
    let (_reply, answer) = sync_channel(1);
    let claim = RequestClaim::default();
    let reply = wait_reply(&answer, Instant::now(), &AtomicBool::new(false), Some(&claim));
    assert_eq!(code(&reply), Some("revoked"));
    assert!(!claim.start(), "the loop must drop it");
}

/// A request the loop started before the deadline is waited for past it, and its own result comes
/// back rather than a claim that nothing ran.
#[test]
fn a_started_request_reports_its_late_result() {
    let (reply, answer) = sync_channel(1);
    let claim = RequestClaim::default();
    assert!(claim.start());
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        reply.send(LoopReply::Written(3, None)).unwrap();
    });
    let result = wait_reply(&answer, Instant::now(), &AtomicBool::new(false), Some(&claim));
    worker.join().unwrap();
    assert!(matches!(result, LoopReply::Written(3, _)));
}

/// A started request whose reply can no longer come, or whose client left, is never called unrun.
#[test]
fn a_started_request_without_a_reply_has_an_unknown_outcome() {
    let later = Instant::now() + Duration::from_secs(60);
    let claim = RequestClaim::default();
    assert!(claim.start());
    let (reply, answer) = sync_channel::<LoopReply>(1);
    let left = wait_reply(&answer, later, &AtomicBool::new(true), Some(&claim));
    assert_eq!(code(&left), Some("outcome_unknown"));
    drop(reply);
    let dropped = wait_reply(&answer, later, &AtomicBool::new(false), Some(&claim));
    assert_eq!(code(&dropped), Some("outcome_unknown"));
}

/// Of the loop and the connection exactly one settles a request, whatever the timing.
#[test]
fn one_side_settles_each_request() {
    for _ in 0..200 {
        let claim = RequestClaim::default();
        let barrier = std::sync::Barrier::new(2);
        let (started, cancelled) = std::thread::scope(|scope| {
            let runner = scope.spawn(|| {
                barrier.wait();
                claim.start()
            });
            barrier.wait();
            let cancelled = claim.cancel();
            (runner.join().unwrap(), cancelled)
        });
        assert_ne!(started, cancelled);
    }
}

/// A started request that never answers is given up after the extra wait, and never called unrun.
#[test]
fn a_started_request_that_stays_silent_has_an_unknown_outcome() {
    let claim = RequestClaim::default();
    assert!(claim.start());
    // The sender stays connected, so only the extended deadline can end the wait.
    let (_reply, answer) = sync_channel::<LoopReply>(1);
    let started = Instant::now();
    let extra = Duration::from_millis(150);
    let open = AtomicBool::new(false);
    let reply = wait_reply_for(&answer, started, &open, Some(&claim), extra);
    assert_eq!(code(&reply), Some("outcome_unknown"));
    assert!(started.elapsed() >= extra, "the extra wait was granted");
}
