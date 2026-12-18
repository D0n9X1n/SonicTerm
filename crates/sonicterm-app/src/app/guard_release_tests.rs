use super::*;
use crate::app::frame_counters::clock_epoch;
use crate::lib_tests::CountAllocations;
use std::time::Duration;

/// A zero offset is a valid miss at the epoch. An earlier start must count as loss, not zero.
#[test]
fn miss_records_distinguish_the_epoch_from_a_pre_epoch_start() {
    let epoch = clock_epoch();
    let before = epoch.checked_sub(Duration::from_secs(1)).unwrap();
    let mut misses = Misses::new();
    misses.note(Some(1), 9, epoch, epoch, epoch, 0);
    misses.note(Some(2), 9, before, epoch, epoch, 1);
    assert_eq!(misses.records, [[1, 9, 0, 0, 0, 0]]);
    assert_eq!(misses.dropped, 1);
}

#[test]
fn only_slow_candidates_retain_both_bounds_and_overflow_is_explicit() {
    // A worker descheduled during unlock may be long only at the upper bound. Retain the
    // uncertainty, count short sections, and never silently discard a broken clock pair.
    let start = clock_epoch();
    let early = start + Duration::from_nanos(LONG_NS - 1);
    let late = early + Duration::from_nanos(1);
    let mut worker = Worker::new();
    let mut misses = Misses::new();
    let counter = CountAllocations::start();
    worker.note(1, 0, Some((early, early)));
    worker.note(2, 0, Some((early, late)));
    worker.note(3, 0, Some((late, early)));
    worker.note(4, 0, None);
    for seq in 5..5 + WORKER_LIMIT as u64 {
        worker.note(seq, 0, Some((late, late)));
    }
    for seq in 1..=MISS_LIMIT as u64 + 1 {
        misses.note(Some(seq), 9, start, late, late, 2);
    }
    assert_eq!(counter.count(), 0);
    drop(counter);
    assert_eq!(worker.records[0], [2, LONG_NS - 1, LONG_NS]);
    assert_eq!((worker.records.len(), worker.dropped), (WORKER_LIMIT, 3));
    assert_eq!(worker.checked, WORKER_LIMIT as u64 + 2);
    assert_eq!((misses.records.len(), misses.dropped), (MISS_LIMIT, 1));
}

#[test]
fn info_profile_captures_complete_release_rows_for_only_three_takes() {
    // The real Info profile filters sonic targets at WARN. Verify that worker rows stay paired
    // with their transfer even when one section is registered across a take boundary.
    use crate::app::guard_correlation::{GuardCorrelation, GuardCorrelationTakeV1};
    #[derive(Clone, Default)]
    struct Sink(std::sync::Arc<parking_lot::Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let captured = Sink::default();
    let writer = captured.clone();
    let sink = move || writer.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_env_filter(sonicterm_logging::filter_for_level(sonicterm_logging::LogLevel::Info))
        .with_writer(sink)
        .finish();
    let mut recorder = GuardCorrelation::with_release_bounds(true);
    let (log, _owner) = recorder.attach(7);
    let mut pending = log.register().unwrap();
    sonicterm_logging::test_capture::with_default(subscriber, || {
        assert!(matches!(recorder.take(), GuardCorrelationTakeV1::Taken(_)));
        let start = Instant::now();
        let end = start + Duration::from_millis(3);
        pending.bounds = Some((end, end));
        pending.publish(start, start);
        for _ in 0..3 {
            assert!(matches!(recorder.take(), GuardCorrelationTakeV1::Taken(_)));
        }
    });
    assert!(!log.register().unwrap().armed);
    let output = String::from_utf8(captured.0.lock().clone()).unwrap();
    let rows: Vec<serde_json::Value> = output
        .lines()
        .map(|line| {
            let (_, body) = line.split_once("sonic::perf_release: release_bounds ").unwrap();
            serde_json::from_str(body).unwrap()
        })
        .collect();
    assert_eq!(rows.len(), 6);
    for (index, pair) in rows.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(pair[0]["kind"], "worker");
        assert_eq!(pair[1]["kind"], "ui");
        assert_eq!(pair[0]["take_seq"], index + 1);
        assert_eq!(pair[0]["taken_at_ns"], pair[1]["taken_at_ns"]);
        assert_eq!(pair[0]["checked"], usize::from(index == 1));
    }
    assert_eq!(rows[2]["records"][0][0], 1);
}
