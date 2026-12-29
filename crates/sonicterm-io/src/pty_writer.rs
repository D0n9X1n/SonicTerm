use super::*;

/// Free a written or discarded message's `bytes`, then its `custody`: a sensitive reply's ticket
/// and budget lease are released only once its clipboard text is gone.
fn release(bytes: Outgoing, custody: Option<Box<dyn std::any::Any + Send>>) {
    drop(bytes);
    drop(custody);
}

/// The reply to write in this turn: nothing but the end of a direct one while the input is owed it,
/// so no spool failure can keep it, else the spool's oldest replies.
fn next_reply(
    replies: &ReplyReader,
    turn: &crate::reply_spool::DirectInput,
) -> std::io::Result<Option<Vec<u8>>> {
    if turn.owes_rest() {
        // When: owes_rest holds, the spool waits for the turn asked for here.
        replies.wake_again();
        return Ok(Some(Vec::new()));
    }
    replies.pop()
}

// Ordering: queued_bytes, in_flight_bytes, operation Relaxed; closing SeqCst;
// writer_on, input_completed Release.
pub(super) fn spawn_writer_thread(
    mut writer: Box<dyn Write + Send>,
    rx: Receiver<Outgoing>,
    cancel: Receiver<()>,
    queued_bytes: Arc<AtomicUsize>,
    progress: Arc<PtyWriterProgress>,
    replies: ReplyReader,
) -> PtyIoThread {
    let (done_tx, done) = crossbeam_channel::bounded(1);
    let handle = thread::Builder::new()
        .name("sonic-pty-writer".into())
        .spawn(move || {
            let _active = ActivePtyIoThread::enter();
            crate::enter_interactive_thread();
            let mut last_was_reply = false;
            let reply_wake = replies.wake.clone();
            let direct = replies.direct();
            let sensitive = replies.sensitive.clone();
            // One selector for every turn, so waiting allocates nothing.
            let mut select = crossbeam_channel::Select::new();
            let cancel_ready = select.recv(&cancel);
            let input_ready = select.recv(&rx);
            let sensitive_ready = select.recv(&sensitive);
            let reply_ready = select.recv(&reply_wake);
            // Cancellation, closing and a disconnected input channel end the writer on purpose.
            let mut exit = TERMINAL_STOPPED;
            loop {
                let cancelled =
                    !matches!(cancel.try_recv(), Err(crossbeam_channel::TryRecvError::Empty));
                if cancelled {
                    // When: cancelled is true, stop before beginning another native write.
                    break;
                }
                // A ready UI message gets the next turn after each reply chunk.
                // Otherwise select fairly between UI input and the reply wake hint.
                // The input's lock is taken before a message leaves its queue, so a reply that skips
                // this thread finds the message waiting or the lock taken, and never passes it.
                let ui_turn = last_was_reply.then(|| (direct.lock(), rx.try_recv()));
                // A sensitive reply's custody (its clipboard lease) is dropped only after its write.
                let (bytes, is_reply, custody, mut turn) = if let Some((turn, Ok(bytes))) = ui_turn
                {
                    (bytes, false, None, turn)
                } else {
                    // When: ui_turn is absent, park until cancellation or any source becomes ready.
                    drop(ui_turn);
                    let ready = select.ready();
                    if ready == cancel_ready {
                        // When: cancel_ready is reported, stop before taking another message.
                        break;
                    }
                    let turn = direct.lock();
                    let taken = if ready == input_ready {
                        rx.try_recv().map(|bytes| (bytes, false, None))
                    } else if ready == sensitive_ready {
                        // When: sensitive_ready is reported, its custody travels with the bytes.
                        sensitive.try_recv().map(|reply| {
                            let (bytes, custody) = reply.into_parts();
                            (Bytes::from(bytes), true, Some(custody))
                        })
                    } else {
                        // When: neither input nor a sensitive reply is ready, `reply_wake` is.
                        let _ = reply_wake.try_recv();
                        match next_reply(&replies, &turn) {
                            Ok(reply) => reply
                                .map(|bytes| (Bytes::from(bytes), true, None))
                                .ok_or(crossbeam_channel::TryRecvError::Empty),
                            Err(error) => {
                                // When: next_reply fails, no reply can follow, and only input is served.
                                if !progress.closing.load(Ordering::SeqCst) {
                                    tracing::warn!(%error, "PTY reply spool read failed");
                                }
                                select.remove(reply_ready);
                                continue;
                            }
                        }
                    };
                    match taken {
                        Ok((bytes, is_reply, custody)) => (bytes, is_reply, custody, turn),
                        Err(crossbeam_channel::TryRecvError::Disconnected) => {
                            // When: a source is Disconnected, it is the input's: the reader keeps the others.
                            break;
                        }
                        Err(crossbeam_channel::TryRecvError::Empty) => {
                            // When: the source is Empty after all, wait again.
                            continue;
                        }
                    }
                };
                last_was_reply = is_reply;
                if !is_reply {
                    // Only UI admissions charged queued_bytes; replies own separate storage.
                    queued_bytes.fetch_sub(bytes.len(), Ordering::Relaxed);
                }
                let rest = replies.take_rest(&mut turn);
                progress.in_flight_bytes.store(rest.len() + bytes.len(), Ordering::Relaxed);
                let on = if is_reply { WRITER_ON_REPLY } else { WRITER_ON_INPUT };
                progress.writer_on.store(on, Ordering::Release);
                progress.begin(PtyWriterPhase::Writing);
                if let Err(e) = writer.write_all(&rest).and_then(|()| writer.write_all(&bytes)) {
                    // When: `write_all` fails, report it unless cancellation intentionally interrupted I/O.
                    let intentional =
                        cancel.try_recv().is_ok() || progress.closing.load(Ordering::SeqCst);
                    if !intentional {
                        tracing::warn!("pty write error: {e}");
                        exit = TERMINAL_FAILED_WRITE;
                    }
                    replies.fail(e);
                    release(bytes, custody);
                    break;
                }
                progress.begin(PtyWriterPhase::Flushing);
                if let Err(error) = writer.flush() {
                    // When: flush fails, preserve the actual native failure rather than reporting a completed write.
                    let intentional =
                        cancel.try_recv().is_ok() || progress.closing.load(Ordering::SeqCst);
                    if !intentional {
                        tracing::warn!(%error, "pty flush error");
                        exit = TERMINAL_FAILED_FLUSH;
                    }
                    replies.fail(error);
                    release(bytes, custody);
                    break;
                }
                drop(turn);
                // The bytes are written, so they are freed and then a sensitive reply's lease and
                // ticket are released.
                release(bytes, custody);
                if !is_reply {
                    // Only a flushed user-input message completes an admitted ordinal.
                    progress.input_completed.fetch_add(1, Ordering::Release);
                }
                progress.writer_on.store(WRITER_ON_IDLE, Ordering::Release);
                progress.count_message();
                progress.in_flight_bytes.store(0, Ordering::Relaxed);
                progress.operation.store(0, Ordering::Relaxed);
            }
            // Recorded before the queue drops, so no admission succeeds unrecorded after this point,
            // and the messages left in it stop counting as held.
            progress.record_terminal(exit, &queued_bytes);
            // Reader lifetime, not surviving producer clones, owns pending spill storage.
            drop(replies);
            progress.in_flight_bytes.store(0, Ordering::Relaxed);
            progress.operation.store(3, Ordering::Relaxed);
            let _ = done_tx.send(());
        })
        // PANIC: see `spawn_reader_thread` rationale above — OS-level
        // thread-spawn failure at PTY init is unrecoverable.
        .expect("spawn pty writer");
    PtyIoThread { handle: Some(handle), done, failed: false }
}

#[cfg(test)]
#[path = "pty_writer_tests.rs"]
mod pty_writer_tests;

#[cfg(test)]
#[path = "pty_writer_direct_tests.rs"]
mod pty_writer_direct_tests;
