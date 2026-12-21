use super::*;
use crate::app::spawn_pane::spawn_pane_tests::pane_and_worker_handles;

// A viewport wake during a synchronized batch must not publish the prefix. A silent writer
// reaches the UI once at the published deadline, with the original epoch and complete rows.
#[test]
fn held_display_demand_survives_a_quiet_synchronized_deadline() {
    use super::super::spawn_pane_tests::{published_deadline, test_base, worker_step};
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let mut flush = OutputFlush::new(1, &handles);
    let mut sends = Vec::new();
    let start = test_base();
    worker_step(&handles, &mut flush, b"\x1b[?2026hA", start, &mut sends);
    let deadline = published_deadline(&handles);
    let requested = pane.display_key();
    pane.request_view(requested);
    let (_output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (_policy, policy) = crossbeam_channel::bounded(1);
    let wake =
        worker.wait_for_input(&receiver, &policy, flush.wait(start), &handles, &flush, || {
            panic!("a demand wake cannot release synchronized output")
        });
    assert_eq!(wake, None);
    assert!(worker.wakeups().is_empty());
    assert!(!pane.publication.has_ready());
    let early = deadline - Duration::from_nanos(1);
    worker_step(&handles, &mut flush, b"B", early, &mut sends);
    assert!(sends.is_empty());
    flush.on_quiet(&handles, early, || panic!("early synchronized release"));
    assert!(!pane.publication.has_ready());
    flush.on_quiet(&handles, deadline, || {
        worker.flush(&handles, || {
            assert!(pane.publication.has_ready());
            sends.push(handles.output_generation.load(Ordering::Acquire));
        });
    });
    assert_eq!(sends, [2]);
    let view = pane.take_ready_view(requested).unwrap();
    let state = view.payload.facts.synchronized_output();
    assert_eq!((state.set, state.epoch, state.resets), (true, 1, 0));
    assert_eq!(view.output_generation, 2);
    let row = view.payload.grid.row_at_abs(0).unwrap();
    assert_eq!((row[0].ch, row[1].ch), ('A', 'B'));
    flush.on_quiet(&handles, deadline, || panic!("duplicate deadline release"));
    worker.service(&handles, || panic!("returned credit repeated the same generation"));
    assert!(!pane.publication.has_ready());
}

// A reset followed by another set in one batch earns one release. The new hold must not
// consume that credit or lend the following batch's pixels to the first publication.
#[test]
fn synchronized_reopen_publishes_the_reset_batch_before_the_next_deadline() {
    use super::super::spawn_pane_tests::{published_deadline, test_base, worker_step};
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let mut flush = OutputFlush::new(1, &handles);
    let mut sends = Vec::new();
    let start = test_base();
    let requested = pane.display_key();
    pane.request_view(requested);
    worker_step(&handles, &mut flush, b"\x1b[?2026hA", start, &mut sends);
    assert!(sends.is_empty());
    let reopened = start + Duration::from_millis(1);
    let batch = b"B\x1b[?2026lC\x1b[?2026hD";
    flush.receive(batch.len(), reopened);
    publish_pane_vt_batch_with(
        &handles,
        batch,
        None,
        &mut None,
        &mut flush.sync_latch,
        |_| Err(crate::app::media::KittyError::Invalid),
        |_| {},
        || reopened,
        |_| {},
    );
    flush.after_batch(&handles, reopened, || {
        worker.flush(&handles, || sends.push(handles.output_generation.load(Ordering::Acquire)));
    });
    assert_eq!(sends, [2]);
    let reset = pane.take_ready_view(requested).unwrap();
    let state = reset.payload.facts.synchronized_output();
    assert_eq!((state.set, state.epoch, state.resets), (true, 2, 1));
    assert_eq!(reset.output_generation, 2);
    let deadline = published_deadline(&handles);
    worker_step(&handles, &mut flush, b"E", reopened, &mut sends);
    assert_eq!(sends, [2]);
    assert!(!pane.publication.has_ready());
    flush.on_quiet(&handles, deadline, || {
        worker.flush(&handles, || sends.push(handles.output_generation.load(Ordering::Acquire)));
    });
    let latest = pane.take_ready_view(requested).unwrap();
    assert_eq!(sends, [2, 3]);
    assert_eq!(latest.output_generation, 3);
    assert!(latest.serial > reset.serial);
    let first = reset.payload.grid.row_at_abs(0).unwrap();
    assert_eq!((first[3].ch, first[4].ch), ('D', ' '));
    assert_eq!(latest.payload.grid.row_at_abs(0).unwrap()[4].ch, 'E');
}

// Keep a separate holder bounded so a blocking worker regression fails instead of hanging.
#[test]
fn draw_media_text_publication_never_waits_for_the_image_store() {
    let (mut pane, handles) = pane_and_worker_handles();
    let images = Arc::clone(&pane.inline_images);
    let (acquired, ready) = crossbeam_channel::bounded(1);
    let (release, resume) = crossbeam_channel::bounded(1);
    let wait = Duration::from_secs(5);
    std::thread::scope(|scope| {
        let holder = scope.spawn(move || {
            let _guard = images.lock();
            acquired.try_send(()).unwrap();
            resume.recv_timeout(wait)
        });
        ready.recv_timeout(wait).unwrap();
        let requested = pane.display_key();
        pane.request_view(requested);
        let mut worker = SnapshotWorker::start(&pane);
        worker.service(&handles, || {});
        assert!(pane.take_ready_view(requested).is_some());
        worker.finish();
        pane.display_changed();
        pane.request_view(pane.display_key());
        let local = pane.service_local_view();
        let sent = release.try_send(());
        assert_eq!(holder.join().unwrap(), Ok(()), "capture waited for the writer");
        sent.unwrap();
        assert!(local && pane.publication.has_ready());
    });
}

// Ready, committed and detached text readers must not keep a single image-list reference.
#[test]
fn draw_media_publications_do_not_own_pixels() {
    let (mut pane, handles) = pane_and_worker_handles();
    process_pane_vt_batch_and_publish(
        &handles,
        b"\x1bPq#1~~-~~\x1b\\",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| panic!("unexpected reply"),
    );
    let list = pane.inline_images.try_snapshot().unwrap().images;
    assert_eq!(list.len(), 1);
    assert_eq!(Arc::strong_count(&list), 2);
    pane.activate_display();
    let held = Arc::clone(pane.display_view().unwrap());
    pane.display_changed();
    pane.request_view(pane.display_key());
    assert!(pane.service_local_view());
    assert_eq!(Arc::strong_count(&list), 2);
    pane.hide_display();
    assert_eq!(Arc::strong_count(&list), 2);
    drop(held);
}
