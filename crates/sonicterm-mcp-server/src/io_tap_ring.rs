//! Two byte-bounded streams with one admission sequence. Only filtered bytes enter storage.

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sonicterm_vt::vt::ByteRedactor;
use std::collections::VecDeque;
use std::time::Instant;

const CAPACITY: usize = 256 * 1024;
const SEGMENTS: usize = 4096;
const PREVIEW: usize = 96;

struct Segment {
    order: u64,
    elapsed_ms: u64,
    len: usize,
}

struct Direction {
    filter: ByteRedactor,
    bytes: VecDeque<u8>,
    segments: VecDeque<Segment>,
}

impl Direction {
    fn new(filter: ByteRedactor) -> Self {
        Self {
            filter,
            bytes: VecDeque::with_capacity(CAPACITY),
            segments: VecDeque::with_capacity(SEGMENTS),
        }
    }

    /// Respect byte and record limits independently so one-byte writes cannot grow metadata.
    fn append(&mut self, bytes: &[u8], order: u64, elapsed_ms: u64) -> usize {
        let mut len = 0;
        let mut dropped = 0;
        self.filter.filter(bytes, |byte| {
            if self.bytes.len() == CAPACITY {
                self.bytes.pop_front();
                dropped += 1;
                if let Some(oldest) = self.segments.front_mut() {
                    oldest.len -= 1;
                    if oldest.len == 0 {
                        self.segments.pop_front();
                    }
                } else {
                    // When: segments is empty, this write alone overflows the ring.
                    len -= 1;
                }
            }
            self.bytes.push_back(byte);
            len += 1;
        });
        if len != 0 {
            if self.segments.len() == SEGMENTS {
                // If the segment table fills before the byte ring, report the evicted record too.
                let old = self.segments.pop_front().unwrap();
                self.bytes.drain(..old.len);
                dropped += old.len;
            }
            self.segments.push_back(Segment { order, elapsed_ms, len });
        }
        dropped
    }
}

pub(super) struct Streams {
    input: Direction,
    output: Direction,
    start: Instant,
    sequence: u64,
    dropped: usize,
}

pub(super) const CHARGE: usize = 2 * (CAPACITY + SEGMENTS * std::mem::size_of::<Segment>());

impl Streams {
    pub(super) fn new(input: ByteRedactor, output: ByteRedactor) -> Self {
        Self {
            input: Direction::new(input),
            output: Direction::new(output),
            start: Instant::now(),
            sequence: 0,
            dropped: 0,
        }
    }

    pub(super) fn record(&mut self, input: bool, bytes: &[u8]) {
        let stream = if input { &mut self.input } else { &mut self.output };
        let loss = stream.append(bytes, self.sequence, self.start.elapsed().as_millis() as u64);
        self.dropped = self.dropped.saturating_add(loss);
        self.sequence += 1;
    }

    /// Charge a conservative worst case for escaped previews, base64 and both JSON envelopes
    /// before consuming a byte. Formatting and encoding occur outside the producer mutex.
    pub(super) fn page(&mut self, mut maximum: usize, limit: usize) -> (Vec<Record>, usize) {
        let mut room = limit.saturating_sub(384);
        let mut page = Vec::new();
        while maximum > 0 && room > 160 {
            let (stream, direction) =
                match (self.input.segments.front(), self.output.segments.front()) {
                    (None, None) => {
                        // When: input and output segments are both empty, no complete bytes remain.
                        break;
                    }
                    (Some(left), Some(right)) if right.order < left.order => {
                        (&mut self.output, "out")
                    }
                    (Some(_), _) => (&mut self.input, "in"),
                    _ => (&mut self.output, "out"),
                };
            let segment = stream.segments.front_mut().unwrap();
            let mut take = segment.len.min(maximum);
            // Each source byte needs at most four base64 characters and, for a preview,
            // ten bytes after escaping both the inner JSON and its text-content wrapper.
            let cost = |size: usize| 144 + size.div_ceil(3) * 4 + size.min(PREVIEW) * 10;
            while cost(take) > room {
                take /= 2;
            }
            if take == 0 {
                // When: take reaches zero, no more complete records fit in this response.
                break;
            }
            page.push(Record {
                direction,
                elapsed_ms: segment.elapsed_ms,
                bytes: stream.bytes.drain(..take).collect(),
            });
            segment.len -= take;
            if segment.len == 0 {
                stream.segments.pop_front();
            }
            room -= cost(take);
            maximum -= take;
        }
        (page, std::mem::take(&mut self.dropped))
    }
}

pub(super) struct Record {
    direction: &'static str,
    elapsed_ms: u64,
    bytes: Vec<u8>,
}

impl Record {
    pub(super) fn encode(self) -> Value {
        let preview: String = self
            .bytes
            .iter()
            .take(PREVIEW)
            .flat_map(|byte| std::ascii::escape_default(*byte))
            .map(char::from)
            .collect();
        json!({"direction":self.direction,"ms":self.elapsed_ms,"base64":STANDARD.encode(&self.bytes),"preview":preview})
    }
}
