//! Bounded ready work keeps the original read and publication boundaries.

use super::super::spawn_pane_tests::*;
use super::*;
use crossbeam_channel::bounded;
use sonicterm_mcp_server::test_support::SignalProbe;

/// Compare one blocking receive per turn with draining the ready queue. Each prefix ends
/// on the same original read, including incomplete UTF-8, CSI, OSC and a media terminator.
#[test]
fn adaptive_pty_preserves_every_read_reply_echo_and_publication() {
    let chunks: &[&[u8]] = &[
        b"ab\x1b[5nX\x1b[6n\xe7",
        b"\x95\x8c\x1b[?20",
        b"26h\x1b]2;ti",
        b"tle\x07\x1b[?2026$p\x1b[?2026l",
        b"\x1b]1337;File=inline=1:AAAA\x07",
        b"Y\x1b[5nZ",
    ];
    let run = |drain: bool| {
        let (_pane, handles, watch) = echo_worker(80, 24, 100);
        let base = test_base();
        let stats = &handles.frame_counters.as_ref().unwrap().vt;
        arm_echo_timeline(&watch, &handles, 1, base);
        let mut flush = OutputFlush::new(1, &handles);
        let mut replies = Vec::new();
        let mut sends = Vec::new();
        let mut snapshots = Vec::new();
        let mut media = 0;
        let mut bytes_seen = 0;
        let mut consume = |bytes: &[u8], at| {
            let previous = snapshots.len() as u64;
            let read = base + Duration::from_millis(previous + 1);
            flush.receive(bytes.len(), at);
            let mut reply = |packet: Vec<u8>| {
                assert!(handles.parser.try_lock().is_some());
                assert_eq!(handles.output_generation.load(Ordering::Acquire), previous);
                replies.push((previous, packet));
            };
            handles.take_ready_output(at, &mut reply, |reply| {
                publish_pane_vt_batch_with(
                    &handles,
                    bytes,
                    Some(read),
                    &mut None,
                    &mut flush.sync_latch,
                    |_| {
                        assert!(handles.parser.try_lock().is_some());
                        assert_eq!(handles.change_signal.sequence(), previous);
                        media += 1;
                        Err(crate::app::media::KittyError::Invalid)
                    },
                    |_| {},
                    || at,
                    reply,
                );
            });
            bytes_seen += bytes.len() as u64;
            assert_eq!(stats.parse_bytes.load(Ordering::Relaxed), bytes_seen);
            assert_eq!(handles.output_generation.load(Ordering::Acquire), previous + 1);
            assert_eq!(handles.change_signal.sequence(), previous + 1);
            flush.after_batch(&handles, at, || sends.push(handles.change_signal.sequence()));
            let parser = handles.parser.lock();
            let grid = parser.grid();
            snapshots.push((
                grid.row(0).iter().cloned().collect::<Vec<_>>(),
                grid.cursor.col,
                published_sync(&handles),
                sections_parsed(stats),
            ));
        };
        let at = base + Duration::from_millis(7);
        let (sender, output) = bounded(chunks.len());
        let (_wake, policy) = bounded(1);
        for &chunk in chunks {
            sender.try_send(chunk).unwrap();
        }
        drop(sender);
        let mut turns = 0;
        while let Ok(first) = output.try_recv() {
            turns += 1;
            if drain {
                turn(first, &output, &policy, &handles, || at, &mut consume);
            } else {
                consume(first, at);
            }
        }
        flush.on_disconnect(|| sends.push(handles.change_signal.sequence()));
        assert_eq!(sends, [4, 6]);
        assert_eq!(media, 1);
        assert_eq!(stats.batches.load(Ordering::Relaxed), chunks.len() as u64);
        assert_eq!(replies[0], (0, b"\x1b[0n\x1b[1;4R".to_vec()));
        assert_eq!(replies.last().unwrap(), &(5, b"\x1b[0n".to_vec()));
        let appearance = echo_trace(&watch).appearance.unwrap();
        assert_eq!((appearance.generation, appearance.parsed_at), (1, at));
        assert_eq!(chunk_reads(&echo_timeline_of(&watch, 1)), [1_000_000]);
        (turns, (snapshots, replies))
    };
    let (single, expected) = run(false);
    let (grouped, actual) = run(true);
    assert_eq!(actual, expected);
    assert_eq!((single, grouped), (chunks.len(), 1));
}

/// A media terminator at the end of a read leaves one zero-byte yield. Verify the
/// exact parser boundary independently, then check the worker retries the entire suffix.
#[test]
fn adaptive_pty_zero_consumption_retries_without_an_extra_publication() {
    let image = b"\x1b]1337;File=inline=1:AAAA\x07";
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(80, 24), None, CaptureStagingPool::new());
    assert_eq!(parser.advance_with_replies(image).0, image.len());
    assert_eq!(parser.advance_with_replies(b"tail").0, 0);
    assert_eq!(parser.advance_with_replies(b"tail").0, 4);
    let (_pane, handles, _watch) = echo_worker(80, 24, 100);
    let stats = &handles.frame_counters.as_ref().unwrap().vt;
    echo_batch(&handles, image, test_base());
    let before = sections_parsed(stats);
    echo_batch(&handles, b"tail", test_base());
    assert_eq!(sections_parsed(stats) - before, 2);
    assert_eq!(stats.parse_bytes.load(Ordering::Relaxed), image.len() as u64 + 4);
    assert_eq!(handles.change_signal.sequence(), 2);
    assert_eq!(handles.output_generation.load(Ordering::Acquire), 2);
    let parser = handles.parser.lock();
    assert_eq!(parser.grid().row(0).iter().take(4).map(|cell| cell.ch).collect::<String>(), "tail");
}

/// The worker takes only ready chunks, never prefetches beyond a stop, and returns to
/// selection at a policy wake, elapsed-work limit, byte limit or the small-read cap.
#[test]
fn adaptive_pty_turn_bounds_keep_backpressure_and_service_policy() {
    let (_pane, handles) = pane_and_worker_handles();
    let base = test_base();
    let run = |size, elapsed, policy_ready| {
        // The backpressured queue still borrows the unread slices when its endpoints drop.
        let bytes = vec![b'x'; size];
        let (sender, output) = bounded(sonicterm_io::pty::PTY_OUTPUT_QUEUE_CAPACITY);
        let (wake, policy) = bounded(1);
        while !sender.is_full() {
            sender.try_send(bytes.as_slice()).unwrap();
        }
        assert!(sender.try_send(bytes.as_slice()).is_err());
        if policy_ready {
            wake.try_send(1).unwrap();
        }
        let count = std::cell::Cell::new(0u32);
        turn(
            output.try_recv().unwrap(),
            &output,
            &policy,
            &handles,
            || base + elapsed * count.get(),
            |chunk, _| {
                assert_eq!(chunk, bytes.as_slice());
                count.set(count.get() + 1);
            },
        );
        assert_eq!(
            output.len() + count.get() as usize,
            sonicterm_io::pty::PTY_OUTPUT_QUEUE_CAPACITY
        );
        assert_eq!(!policy.is_empty(), policy_ready);
        count.get()
    };
    assert_eq!(run(1, Duration::ZERO, true), 1);
    assert_eq!(run(1, Duration::from_millis(1), false), 1);
    assert_eq!(run(64 * 1024, Duration::ZERO, false), 1);
    assert_eq!(run(32 * 1024, Duration::ZERO, false), 2);
    assert_eq!(run(1, Duration::from_micros(500), false), 2);
    assert_eq!(run(1, Duration::ZERO, false), 8);
}

/// When an event is already queued, the worker can publish the tail to its token
/// before parking instead of waking again after quiet. The next acknowledged turn is fresh.
#[test]
fn adaptive_pty_outstanding_tail_is_covered_before_the_quiet_wait() {
    let (_pane, handles, watch) = echo_worker(80, 24, 100);
    let base = test_base();
    let mut flush = OutputFlush::new(1, &handles);
    let mut sends = Vec::new();
    echo_worker_step(&handles, &mut flush, b"\x1b[?2026h\x1b[?2026l", base, &mut sends);
    assert_eq!(sends, [echo_window()]);
    arm_echo(&watch, &handles, 1, (0, 0, 'X'), base);
    let at = base + Duration::from_millis(1);
    echo_worker_step(&handles, &mut flush, b"X", at, &mut sends);
    assert_eq!(sends, [echo_window()]);
    assert_eq!(flush.wait(at), PANE_IDLE_WAIT);
    let trace = echo_trace(&watch);
    assert_eq!(trace.appearance.unwrap().generation, 2);
    assert_eq!(trace.publication.unwrap().published_at, at);
    assert_eq!(
        trace.delivery.unwrap().outcome,
        crate::app::echo_watch::EchoDeliveryOutcome::Suppressed
    );
    handles.output_outstanding.swap(false, Ordering::AcqRel);
    flush.on_quiet(&handles, at + Duration::from_millis(3), || panic!("duplicate tail"));
    echo_worker_step(&handles, &mut flush, b"Y", at, &mut sends);
    assert_eq!(flush.wait(at), crate::app::PTY_REDRAW_QUIESCENT);
    flush.on_disconnect(|| sends.extend(echo_flush(&handles, at, true)));
    assert_eq!(sends, [echo_window(), echo_window()]);
}

/// A buffered read can be older than the input even when dequeued later. Conversely the
/// next ready read may arrive after the worker has already sampled its turn clock.
#[test]
fn foreground_echo_uses_native_read_order_not_dequeue_order() {
    let (_pane, handles) = pane_and_worker_handles();
    let base = test_base();
    let input = base + Duration::from_nanos(1_500_500);
    let before = input - Duration::from_nanos(1);
    let after = input + Duration::from_nanos(1);
    let mut observed = Vec::new();
    // An equal read cannot prove ordering. A later read must still be able to claim the hint.
    for (read_at, dequeued) in [(before, after), (input, after), (after, before)] {
        let mut flush = OutputFlush::new(1, &handles);
        handles.change_signal.arm_input_flush(input);
        flush.receive(1, dequeued);
        publish_pane_vt_batch_with(
            &handles,
            b"a",
            Some(read_at),
            &mut None,
            &mut flush.sync_latch,
            |_| Err(crate::app::media::KittyError::Invalid),
            |_| {},
            || after,
            |_| {},
        );
        let mut sent = false;
        flush.after_batch(&handles, after, || sent = true);
        observed.push((sent, handles.change_signal.take_input_flush(after)));
    }
    assert_eq!(observed, [(false, true), (false, true), (true, false)]);
}

/// The latest write buys one flush, not an unpaced stream. A pending older read cannot
/// take it, and a synchronized batch spends it without publishing a partial update.
#[test]
fn foreground_echo_flush_is_single_use_and_respects_synchronized_output() {
    let (_pane, handles) = pane_and_worker_handles();
    let mut flush = OutputFlush::new(1, &handles);
    let base = test_base();
    let input = base + Duration::from_millis(1);
    let read = input + Duration::from_micros(1);
    let mut sends = Vec::new();
    handles.change_signal.arm_input_flush(base);
    handles.change_signal.arm_input_flush(input);
    worker_step(&handles, &mut flush, b"older", base, &mut sends);
    assert!(sends.is_empty());
    worker_step(&handles, &mut flush, b"edit", read, &mut sends);
    assert_eq!(sends, [2]);
    worker_step(&handles, &mut flush, b"tail", read, &mut sends);
    assert_eq!(sends, [2]);
    assert_eq!(flush.wait(read), crate::app::PTY_REDRAW_QUIESCENT);
    handles.change_signal.arm_input_flush(input);
    worker_step(&handles, &mut flush, b"\x1b[?2026hheld", read, &mut sends);
    assert_eq!(sends, [2]);
    worker_step(&handles, &mut flush, b"\x1b[?2026l", read, &mut sends);
    assert_eq!(sends, [2, 5]);
    worker_step(&handles, &mut flush, b"more", read, &mut sends);
    assert_eq!(sends, [2, 5]);
    assert_eq!(flush.wait(read), crate::app::PTY_REDRAW_QUIESCENT);
}

/// A silent write expires without scheduling work. A refusal can restore a prior write,
/// but cannot revive a hint already consumed by a concurrent worker.
#[test]
fn foreground_echo_expiry_and_refusal_preserve_the_latest_unspent_write() {
    let (pane, handles) = pane_and_worker_handles();
    let signal = &pane.change_signal;
    let base = test_base();
    signal.arm_input_flush(base);
    assert!(!handles.change_signal.take_input_flush(base + SYNC_OUTPUT_TIMEOUT));
    let (older, _) = signal.arm_input_flush(base);
    let later = base + Duration::from_millis(1);
    let (refused, previous) = signal.arm_input_flush(later);
    assert_eq!(previous, older);
    signal.restore_input_flush(refused, previous);
    assert!(handles.change_signal.take_input_flush(base + Duration::from_micros(1)));
    signal.arm_input_flush(base);
    let (refused, previous) = signal.arm_input_flush(later);
    assert!(handles.change_signal.take_input_flush(later + Duration::from_micros(1)));
    signal.restore_input_flush(refused, previous);
    assert!(!handles.change_signal.take_input_flush(later + Duration::from_micros(1)));
}

/// A refused send and a suppressed send are not notifications. The high-water mark
/// samples the bounded backlog after each receive and must not be counted as a delta.
#[test]
fn adaptive_pty_records_queue_peak_and_only_accepted_notifications() {
    let counters = crate::app::frame_counters::AppFrameCounters::new();
    let (_pane, handles) = counting_worker_handles(&counters.vt);
    *handles.redraw_target.lock() = Some(echo_window());
    let (sender, output) = bounded(8);
    let (_wake, policy) = bounded(1);
    for byte in 0..8u8 {
        sender.try_send([byte]).unwrap();
    }
    let base = test_base();
    let mut seen = Vec::new();
    turn(
        output.try_recv().unwrap(),
        &output,
        &policy,
        &handles,
        || base,
        |bytes, _| seen.push(bytes[0]),
    );
    handles.send_output_with(|_| false);
    handles.send_output_with(|_| true);
    handles.send_output_with(|_| panic!("token already held"));
    let record = counters.record();
    assert_eq!(record.count("output_notifications"), Some(1));
    assert_eq!(record.count("output_queue_peak"), Some(7));
    assert_eq!(record.count("ready_turns"), Some(1));
    assert_eq!(record.count("flushes_suppressed"), Some(1));
    assert_eq!(seen, (0..8u8).collect::<Vec<_>>());
}
