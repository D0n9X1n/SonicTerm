//! Synthetic admission probes. A refused write is not an input event.

use super::*;

// Observe the same slots as a live handle without spawning a process.
impl PtyWriterProgress {
    fn observe_admissions(&self, observe: impl Fn(&[u8]) + Send + Sync + 'static) {
        self.observer.install(Arc::new(observe));
    }
}

impl PtyReplySender {
    fn observe_admissions(&self, observe: impl Fn(&[u8]) + Send + Sync + 'static) {
        self.observer.install(Arc::new(observe));
    }
}

/// Compare the observer with the writer's actual FIFO, not the caller's attempted writes.
#[test]
fn io_tap_counts_only_successful_queue_admissions_including_drafts() {
    let progress = Arc::new(PtyWriterProgress::new());
    let (sender, receiver) = crossbeam_channel::bounded(3);
    let queued = Arc::new(AtomicUsize::new(0));
    let input = PtyInputSender {
        tx: sender.clone(),
        queued_bytes: queued.clone(),
        writer_progress: progress.clone(),
    };
    let (events, recorded) = std::sync::mpsc::channel();
    progress.observe_admissions(move |bytes| events.send(bytes.to_vec()).unwrap());
    let offer =
        |bytes: Vec<u8>, mark| try_queue_pty_input((&sender, &queued), &progress, bytes, mark);
    input.send(b"key".to_vec()).unwrap();
    offer(b"draft".to_vec(), false).unwrap();
    offer(b"\x1b[200~paste\x1b[201~".to_vec(), true).unwrap();
    assert!(matches!(
        offer(vec![0; MAX_PTY_INPUT_MESSAGE_BYTES + 1], true),
        Err(PtyInputError::MessageTooLarge(_))
    ));
    assert!(matches!(offer(b"full".to_vec(), true), Err(PtyInputError::QueueFull(_))));
    let admitted: Vec<_> = receiver.try_iter().collect();
    assert_eq!(admitted.len(), 3);
    drop(receiver);
    // A writer that is gone without a recorded failure still gives the refused bytes back.
    let queued_before = queued.load(Ordering::SeqCst);
    assert!(matches!(input.send(b"gone".to_vec()), Err(PtyInputError::WriterDisconnected(_))));
    assert_eq!(queued.load(Ordering::SeqCst), queued_before);
    assert_eq!(recorded.try_iter().collect::<Vec<_>>(), admitted);
}

/// Competing producers must publish the writer's admission order, not the order sends return.
#[test]
fn io_tap_concurrent_admissions_follow_fifo_order() {
    let progress = PtyWriterProgress::new();
    let (sender, receiver) = crossbeam_channel::bounded(64);
    let queued = AtomicUsize::new(0);
    let (events, recorded) = std::sync::mpsc::channel();
    progress.observe_admissions(move |bytes| events.send(bytes.to_vec()).unwrap());
    std::thread::scope(|scope| {
        let issue = |producer| {
            for index in 0..16 {
                try_queue_pty_input((&sender, &queued), &progress, vec![producer, index], true)
                    .unwrap();
            }
        };
        for producer in 0..4 {
            scope.spawn(move || issue(producer));
        }
    });
    let admitted: Vec<_> = receiver.try_iter().collect();
    assert_eq!(admitted.len(), 64);
    assert_eq!(recorded.try_iter().collect::<Vec<_>>(), admitted);
}

/// Parser replies use an independent spool; clones made before opt-in must see the same observer.
#[test]
fn io_tap_observes_accepted_vt_replies_but_not_spool_refusals() {
    let (sender, _reader) = reply_spool();
    let existing = sender.clone();
    let (events, recorded) = std::sync::mpsc::channel();
    sender.observe_admissions(move |bytes| events.send(bytes.to_vec()).unwrap());
    existing.send(b"\x1b[1;1R".to_vec()).unwrap();
    assert!(existing.send(vec![0; 32 * 1024 + 1]).is_err());
    sender.close();
    assert!(existing.send(b"late".to_vec()).is_err());
    assert_eq!(recorded.try_iter().collect::<Vec<_>>(), [b"\x1b[1;1R".to_vec()]);
}
