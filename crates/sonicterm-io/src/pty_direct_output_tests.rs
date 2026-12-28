use super::super::{QueuedOutputMeter, RingCharge};
use super::*;

/// A chunk of `text` that no reader produced.
fn chunk(text: &'static [u8]) -> PtyOutputChunk {
    let meter = Arc::new(QueuedOutputMeter::default());
    let ring = RingCharge::new(text.len(), &meter);
    PtyOutputChunk::new(bytes::Bytes::from_static(text), ring, &meter, None)
}

/// An entry whose taker records what it takes.
fn recording() -> (DirectOutput, Arc<Mutex<Vec<u8>>>) {
    let direct = DirectOutput::default();
    let taken = Arc::new(Mutex::new(Vec::new()));
    let record = taken.clone();
    direct.set(Box::new(move |chunk, _| {
        record.lock().extend_from_slice(&chunk);
        None
    }));
    (direct, taken)
}

/// Before the consumer is ready, and after the reader let go of it, output is only queued.
#[test]
fn output_is_queued_while_there_is_no_taker() {
    let direct = DirectOutput::default();
    assert!(direct.offer(chunk(b"early"), &|| true).is_some());
    let (direct, taken) = recording();
    direct.clear();
    assert!(direct.offer(chunk(b"late"), &|| true).is_some());
    assert!(taken.lock().is_empty());
    assert_eq!(Arc::strong_count(&taken), 1, "clear releases what the taker holds");
}

/// A short chunk is taken only when nothing older waits, and a long one never is.
#[test]
fn only_a_short_chunk_with_none_before_it_is_taken() {
    static LONG: [u8; DIRECT_OUTPUT_BYTES + 1] = [b'x'; DIRECT_OUTPUT_BYTES + 1];
    let (direct, taken) = recording();
    assert!(direct.offer(chunk(b"second"), &|| false).is_some());
    assert!(direct.offer(chunk(&LONG), &|| true).is_some());
    assert!(taken.lock().is_empty());
    assert!(direct.offer(chunk(&LONG[1..]), &|| true).is_none());
    assert_eq!(taken.lock().len(), DIRECT_OUTPUT_BYTES);
}

/// What the taker gives back must reach the queue whole.
#[test]
fn a_chunk_the_taker_gives_back_is_queued() {
    let direct = DirectOutput::default();
    direct.set(Box::new(|chunk, _| Some(chunk)));
    let back = direct.offer(chunk(b"busy"), &|| true).expect("given back");
    assert_eq!(&back[..], b"busy");
}
