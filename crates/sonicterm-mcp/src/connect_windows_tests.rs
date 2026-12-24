//! Pins the Windows connection checks: only a server running as the caller's SID is trusted and a
//! failed lookup is refused; only a local pipe name is ever opened; a name with no server pipe is
//! not live; and connecting to our own pipe sends nothing before the server speaks.

use std::io;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    CreateNamedPipeW, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use super::*;

/// The same SID is trusted; another SID, or a failed lookup, is not.
#[test]
fn only_our_sid_is_trusted() {
    assert!(trust_server(Ok("S-1-5-21-1".to_owned()), "S-1-5-21-1"));
    assert!(!trust_server(Ok("S-1-5-21-2".to_owned()), "S-1-5-21-1"));
    assert!(!trust_server(Ok("S-1-5-18".to_owned()), "S-1-5-21-1"), "SYSTEM is another user");
    assert!(!trust_server(Err(io::Error::other("no token")), "S-1-5-21-1"));
}

/// Only `\\.\pipe\` names are local; a UNC or a file path is refused before anything is opened.
#[test]
fn only_a_local_pipe_is_opened() {
    assert!(is_local_pipe(r"\\.\pipe\sonicterm-1"));
    for remote in [r"\\server\pipe\sonicterm-1", r"C:\pipe", "sonicterm-1"] {
        assert!(!is_local_pipe(remote), "{remote}");
        let refused = connect(remote).err().map(|error| error.kind());
        assert_eq!(refused, Some(io::ErrorKind::InvalidInput), "{remote}");
    }
}

/// A unique pipe name for this test.
fn pipe_name(label: &str) -> String {
    format!(r"\\.\pipe\sonicterm-mcp-test-{label}-{}", std::process::id())
}

/// Our own server pipe with one instance, owned by the returned handle.
fn serve(name: &str) -> OwnedHandle {
    serve_instance(name, true, 1)
}

/// One instance of our own server pipe, the `first` of at most `max_instances`.
fn serve_instance(name: &str, first: bool, max_instances: u32) -> OwnedHandle {
    let mut open_mode = PIPE_ACCESS_DUPLEX;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let wide = HSTRING::from(name);
    let handle =
        // SAFETY: `wide` is a NUL-terminated name alive for the call; the handle is owned below.
        unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            max_instances,
            4096,
            4096,
            0,
            None,
        )
    };
    assert!(!handle.is_invalid(), "the test pipe could not be created");
    OwnedHandle(handle)
}

/// A pipe name with a server is live; one with none is not.
#[test]
fn only_a_pipe_with_a_server_is_live() {
    let name = pipe_name("live");
    let _server = serve(&name);
    assert!(listening(&name));
    assert!(!listening(&pipe_name("absent")));
}

/// Connecting to a pipe this user serves passes the SID check, and the client writes nothing
/// before the server speaks.
#[test]
fn our_own_server_is_trusted_and_nothing_is_sent_first() {
    let name = pipe_name("own");
    let server = serve(&name);
    let halves = connect(&name).expect("our own pipe is trusted");
    let mut available = 0u32;
    // SAFETY: `server` is a live pipe handle and `available` is writable; nothing is read.
    unsafe { PeekNamedPipe(server.0, None, 0, None, Some(&mut available), None) }.unwrap();
    assert_eq!(available, 0, "connect sends nothing");
    drop(halves);
}

/// A Win32 failure as the `windows` crate reports it.
fn failure(code: WIN32_ERROR) -> windows::core::Error {
    windows::core::Error::from_hresult(code.to_hresult())
}

/// A busy pipe is tried again after each wait, under one deadline that a lost race never restarts;
/// once it passes, the error says so instead of looking like a missing endpoint.
#[test]
fn a_busy_pipe_is_retried_until_one_deadline() {
    let start = Instant::now();
    let elapsed = std::cell::Cell::new(Duration::ZERO);
    let deadline = start + Duration::from_millis(100);
    // Each wait ends early with a free instance that another client then wins, until the third.
    let attempts = std::cell::Cell::new(0);
    let waits = std::cell::RefCell::new(Vec::new());
    let opened = open_before(
        deadline,
        || start + elapsed.get(),
        || {
            attempts.set(attempts.get() + 1);
            if attempts.get() < 3 {
                Err(failure(ERROR_PIPE_BUSY))
            } else {
                Ok("pipe")
            }
        },
        |timeout_ms| {
            waits.borrow_mut().push(timeout_ms);
            elapsed.set(elapsed.get() + Duration::from_millis(30));
            Ok(())
        },
    );
    assert_eq!(opened.unwrap(), "pipe");
    assert_eq!(*waits.borrow(), [100, 70], "the second wait gets only the time that is left");

    // A pipe that frees up only at the deadline is not opened, however the last wait ended.
    for last_wait in [Ok(()), Err(failure(ERROR_SEM_TIMEOUT))] {
        elapsed.set(Duration::ZERO);
        attempts.set(0);
        let timed_out = open_before(
            deadline,
            || start + elapsed.get(),
            || {
                attempts.set(attempts.get() + 1);
                if attempts.get() == 1 {
                    Err(failure(ERROR_PIPE_BUSY))
                } else {
                    Ok("too late")
                }
            },
            |timeout_ms| {
                elapsed.set(elapsed.get() + Duration::from_millis(u64::from(timeout_ms)));
                last_wait.clone()
            },
        );
        assert_eq!(timed_out.unwrap_err().kind(), ErrorKind::TimedOut);
        assert_eq!(attempts.get(), 1);
    }
}

/// Only a busy pipe is worth waiting for: any other open failure, a server that vanished during
/// the wait and a wait that fails outright all end the connection at once.
#[test]
fn other_failures_are_not_retried() {
    let deadline = Instant::now() + Duration::from_secs(60);
    let missing = open_before(
        deadline,
        Instant::now,
        || Err::<(), _>(failure(ERROR_FILE_NOT_FOUND)),
        |_| panic!("a missing pipe is never waited for"),
    );
    assert_eq!(missing.unwrap_err().kind(), ErrorKind::NotFound);

    // The kind of a failed wait reaches the caller, and the pipe is not opened again.
    for (wait_failure, kind) in
        [(ERROR_FILE_NOT_FOUND, ErrorKind::NotFound), (ERROR_BROKEN_PIPE, ErrorKind::BrokenPipe)]
    {
        let mut opens = 0;
        let failed_wait = open_before(
            deadline,
            Instant::now,
            || {
                opens += 1;
                Err::<(), _>(failure(ERROR_PIPE_BUSY))
            },
            |_| Err(failure(wait_failure)),
        );
        assert_eq!(failed_wait.unwrap_err().kind(), kind);
        assert_eq!(opens, 1);
    }
}

/// Against a real pipe whose only instance is taken, a second client finds it busy, waits, and
/// connects once the server offers another instance; the busy endpoint still counts as live.
#[test]
fn a_second_client_waits_for_the_next_instance() {
    let name = pipe_name("busy");
    let _first_instance = serve_instance(&name, true, 2);
    let _first_client = connect(&name).expect("the first client takes the only instance");
    assert!(listening(&name), "a busy pipe is a live endpoint");
    let wide = HSTRING::from(name.as_str());
    let second_instance = std::cell::RefCell::new(None);
    let opened = open_before(
        Instant::now() + Duration::from_secs(30),
        Instant::now,
        || open_pipe(&wide),
        |timeout_ms| {
            // The first attempt found every instance busy, so the server now offers the next one.
            second_instance.borrow_mut().get_or_insert_with(|| serve_instance(&name, false, 2));
            wait_for_instance(&wide, timeout_ms)
        },
    );
    assert!(opened.is_ok());
    assert!(second_instance.borrow().is_some(), "the second client had to wait");
}

/// Two real clients that start together both connect: the late one blocks in the native wait until
/// the server's next instance appears.
#[test]
fn clients_that_start_together_all_connect() {
    let name = pipe_name("together");
    let _instances = {
        let first = serve_instance(&name, true, 2);
        let clients: Vec<_> = (0..2)
            .map(|_| {
                let name = name.clone();
                std::thread::spawn(move || connect(&name).is_ok())
            })
            .collect();
        let second = serve_instance(&name, false, 2);
        for client in clients {
            assert!(client.join().unwrap());
        }
        (first, second)
    };
}
