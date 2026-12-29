use super::super::vt_test_support::assert_same_output;
use super::*;

thread_local! {
    /// Leave every string to the byte paths, which say what each byte means.
    pub(super) static BYTE_PATHS_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Each kind of string a parser can hold, with the bytes that matter in it. `~` stands for a long run.
const STRINGS: [&[u8]; 28] = [
    b"\x1b]6;~\x07",
    b"\x1b]6;~;~\x1b\\",
    b"\x1b]6;~\x18after",
    b"\x1b]6;~\x1b[31mred",
    b"\x1b]2;title ~\xe2\x80\x9cquoted\xe2\x80\x9d\x07",
    b"\x1b]2;~\x1bXgone\x1b\\",
    b"\x1b]7;file:///~\x1a",
    b"\x1b]22;~~~~\x07text",
    b"\x1b]52;c;~~\x07",
    b"\x1b]52;c;~\x1bZ~\x07text",
    b"\x1b]1337;File=inline=1:~~\x9ctext",
    b"\x1b]1337;File=inline=1:~\x1b~\x1b\\",
    b"\x1b_Ga=T,f=24,s=1,v=1,i=7;~\x1b\\",
    b"\x1b_Ga=t,f=24,s=1,v=1,i=8,m=1;~\x1b\\\x1b_Gm=1;~\x1b~\x1b\\\x1b_Gm=0;~\x9c",
    b"\x1b_Ga=t,i=9;~\x18text",
    b"\x1b_not graphics ~\x1b\\",
    b"\x1bPq#0;2;0;0;0~\x7f~\x1b\\text",
    b"\x1bPq~\x9ctext",
    b"\x1bPq~\x00\xe4~\x1atext",
    b"\x1b]6;~\x00\x0d\x7f\x9c~\x07text",
    b"\x1b]52;pqrs0123456789;~\x07text",
    b"\x1b]1337;Copy=:~~\x07text",
    b"\x1b]133;A;~\x07text",
    b"\x1b]6;file://host/~\x1b\\text",
    b"\x1b]6;~\x1atext",
    b"\x1b]6;~\x1b\x07text",
    b"\x1b]6;~\x1b\x1b\\text",
    b"\x1b]6;~\xe4\xb8\xad~\x07\x1b]6;~\x1b\\text",
];

fn expand(text: &[u8], run: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for &byte in text {
        if byte == b'~' {
            bytes.extend((0..run).map(|index| b"ABCDefgh0123+/?-"[index % 16]));
        } else {
            bytes.push(byte);
        }
    }
    bytes
}

/// A parser that read `chunks`, with the events it raised and the replies it sent.
fn run(chunks: &[&[u8]], pool: &Arc<CaptureStagingPool>) -> (Parser, String) {
    let (reply_tx, reply_rx) = crossbeam_channel::unbounded();
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(20, 4), Some(reply_tx), Arc::clone(pool));
    let mut events = Vec::new();
    for chunk in chunks {
        events.extend(parser.advance(chunk));
    }
    let replies: Vec<Vec<u8>> = reply_rx.try_iter().collect();
    (parser, format!("{events:?} {replies:?}"))
}

/// [`run`] on the byte paths alone.
fn run_by_bytes(bytes: &[u8], pool: &Arc<CaptureStagingPool>) -> (Parser, String) {
    BYTE_PATHS_ONLY.set(true);
    let ran = run(&[bytes], pool);
    BYTE_PATHS_ONLY.set(false);
    ran
}

/// Where a string is cut, and whether slices or single bytes carry it, never changes the screen, the
/// events or the replies.
#[test]
fn strings_mean_the_same_however_they_arrive() {
    let pool = CaptureStagingPool::new();
    for (index, text) in STRINGS.iter().enumerate() {
        for length in [0, 1, 31, 32, 63, 64, 65, 130] {
            let bytes = [expand(text, length), b"\x1b[mX".to_vec()].concat();
            let (expected, told) = run_by_bytes(&bytes, &pool);
            for split in 0..=bytes.len() {
                let (parser, events) = run(&[&bytes[..split], &bytes[split..]], &pool);
                let context = format!("string {index}, runs of {length}, cut at {split}");
                assert_eq!(events, told, "{context}");
                assert_same_output(&parser, &expected, &context);
                assert_eq!(parser.escape_family, expected.escape_family, "{context}");
                assert_eq!(
                    parser.escape_bytes_in_flight, expected.escape_bytes_in_flight,
                    "{context}"
                );
            }
        }
    }
}

/// Payload ends at the first byte that stops it, wherever in a block of bytes that is, and a byte that stops
/// only another kind of string goes with it.
#[test]
fn payload_ends_at_the_first_stop() {
    fn check<const COUNT: usize>(stops: [u8; COUNT]) {
        for length in 0..200 {
            for byte in 0..=u8::MAX {
                let mut bytes = vec![b'x'; length + 70];
                bytes[length] = byte;
                let end = if stops.contains(&byte) { length } else { bytes.len() };
                assert_eq!(length_before(&bytes, stops), end, "{byte:#x} behind {length} bytes");
            }
        }
    }
    check(OSC_STOPS);
    check(APC_STOPS);
    check(IMAGE_STOPS);
}

/// Limits refuse a string at the same byte whether it arrives whole or one byte at a time.
#[test]
fn limits_act_at_the_same_byte() {
    let long = |head: &[u8], length: usize, tail: &[u8]| {
        let body: Vec<u8> = (0..length).map(|index| b'a' + (index % 26) as u8).collect();
        [head, &body, tail].concat()
    };
    let mut cases = Vec::new();
    for extra in 0..3 {
        cases.push(long(b"\x1b]2;", MAX_SEMANTIC_OSC_BYTES - 1 + extra, b"\x07text"));
        cases.push(long(b"\x1b]6;", MAX_ESCAPE_SEQUENCE_BYTES - 6 + extra, b"\x07text"));
        cases.push(long(b"\x1b]52;c;", MAX_CLIPBOARD_CHUNK_BYTES - 1 + extra, b"\x07text"));
        let image = MAX_MEDIA_PAYLOAD_BYTES - 1 + extra;
        cases.push(long(b"\x1b_Ga=t,i=3,f=100;", image, b"\x1b\\text"));
        cases.push(long(b"\x1b_Ga=t,i=3,m=1;AAAA\x1b\\\x1b_Gm=1;", image - 4, b"\x1b\\text"));
        cases.push(long(b"\x1b]1337;File=inline=1:", image, b"\x07text"));
        cases.push(long(b"\x1bPq", image, b"\x1b\\text"));
    }
    for (index, bytes) in cases.iter().enumerate() {
        let context = format!("case {index}");
        let (expected, told) = run_by_bytes(bytes, &CaptureStagingPool::new());
        let (parser, events) = run(&[bytes], &CaptureStagingPool::new());
        assert_eq!(events, told, "{context}");
        assert_same_output(&parser, &expected, &context);
    }
}

/// A slice capture grows and refuses at the same bytes as single bytes, also when another capture
/// holds the growth it would need.
#[test]
fn slices_reserve_and_refuse_like_single_bytes() {
    let floor = MIN_CAPTURE_STAGING_BYTES;
    for growth_taken in [false, true] {
        for length in [0, 1, floor - 1, floor, floor + 1, MAX_MEDIA_PAYLOAD_BYTES + 5] {
            let bytes = vec![b'x'; length];
            let fill = |slice: usize| {
                let pool = CaptureStagingPool::new();
                let kitty = || MediaCapture::new(&pool, MediaProtocol::Kitty, String::new());
                let mut rival = kitty();
                if growth_taken {
                    rival.append_slice(&vec![b'r'; floor + 1]);
                }
                let mut capture = kitty();
                let mut taken = 0;
                while taken < length && !capture.truncated {
                    taken += capture.append_slice(&bytes[taken..length.min(taken + slice)]);
                }
                (taken, capture.data.len(), capture.seen, capture.truncated)
            };
            let context = format!("{length} bytes, growth taken: {growth_taken}");
            assert_eq!(fill(usize::MAX - length), fill(1), "{context}");
        }
    }
}

/// The rest of a refused payload is taken in one call. Taking it byte by byte would search all of
/// the input for the string's end again at each byte.
#[test]
fn a_refused_payload_is_taken_at_once() {
    let pool = CaptureStagingPool::new();
    let mut capture = MediaCapture::new(&pool, MediaProtocol::Iterm2File, String::new());
    let bytes = vec![b'x'; MAX_MEDIA_PAYLOAD_BYTES + 4096];
    let mut taken = capture.append_slice(&bytes);
    assert!(capture.truncated && taken < bytes.len(), "the owner reacts to the first refused byte");
    taken += capture.append_slice(&bytes[taken..]);
    assert_eq!((taken, capture.seen), (bytes.len(), bytes.len()));
}
