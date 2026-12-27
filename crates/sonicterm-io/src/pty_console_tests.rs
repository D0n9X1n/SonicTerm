use std::time::{Duration, Instant};

use super::*;

const SIZE: PtySize = PtySize { rows: 25, cols: 80, pixel_width: 0, pixel_height: 0 };

fn builder(arguments: &[&str]) -> CommandBuilder {
    CommandBuilder::from_argv(arguments.iter().map(OsString::from).collect())
}

fn text(units: &[u16]) -> String {
    String::from_utf16(units.strip_suffix(&[0]).expect("a final NUL")).unwrap()
}

/// A pipe takes a whole buffer without a reader. With the system's default a program would wait after 4 KiB.
#[test]
fn a_console_pipe_holds_its_whole_room_without_a_reader() {
    let (reading, writing) = pipe().unwrap();
    let (mut reading, mut writing) = (File::from(reading), File::from(writing));
    let sent = vec![7u8; CONSOLE_PIPE_BYTES as usize];
    let (done, written) = std::sync::mpsc::channel();
    let expected = sent.clone();
    let writer = std::thread::spawn(move || {
        writing.write_all(&sent).unwrap();
        done.send(()).unwrap();
    });
    let unread = written.recv_timeout(Duration::from_secs(10));
    let mut received = vec![0; expected.len()];
    reading.read_exact(&mut received).unwrap();
    writer.join().unwrap();
    assert!(unread.is_ok(), "the write waited for a reader");
    assert_eq!(received, expected);
}

/// An argument reaches the program as given: quotes, spaces and backslashes are the hard cases.
#[test]
fn arguments_are_quoted_only_where_windows_needs_it() {
    for (argument, expected) in [
        ("plain", "plain"),
        ("", "\"\""),
        ("a b", "\"a b\""),
        (r"C:\dir\", r"C:\dir\"),
        (r"C:\a dir\", r#""C:\a dir\\""#),
        (r#"say "hi""#, r#""say \"hi\"""#),
        (r#"a\\"b"#, r#""a\\\\\"b""#),
        (r"a\b c", r#""a\b c""#),
    ] {
        let mut line = Vec::new();
        append_quoted(argument.as_ref(), &mut line);
        assert_eq!(String::from_utf16(&line).unwrap(), expected, "{argument:?}");
    }
    let line = command_line("C:\\a b\\x.exe".as_ref(), &builder(&["x", "one", "two three"]));
    assert_eq!(text(&line.unwrap()), r#""C:\a b\x.exe" one "two three""#);
    assert!(command_line("x".as_ref(), &builder(&["x", "a\0b"])).is_err());
}

/// A bare name is found on the child's own `PATH` with its extensions; one not found is left to Windows.
#[test]
fn a_program_is_found_on_the_childs_path() {
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("tool.cmd");
    std::fs::write(&program, "").unwrap();
    let mut command = builder(&["tool"]);
    command.env("PATH", root.path());
    command.env("PATHEXT", ".EXE;.cmd");
    assert_eq!(resolve_program(&command), program.as_os_str());
    command.env("PATHEXT", ".EXE");
    assert_eq!(resolve_program(&command), "tool");
    // An absolute path replaces every search folder.
    let absolute = CommandBuilder::new(&program);
    assert_eq!(resolve_program(&absolute), program.as_os_str());
    let mut shell = CommandBuilder::new_default_prog();
    shell.env("ComSpec", r"C:\shell.exe");
    assert_eq!(resolve_program(&shell), r"C:\shell.exe");
}

/// A directory that is gone falls back to the profile, so a pane still opens.
#[test]
fn a_missing_directory_falls_back_to_the_profile() {
    let root = tempfile::tempdir().unwrap();
    let mut command = builder(&["x"]);
    command.env("USERPROFILE", root.path());
    command.cwd(root.path().join("gone"));
    let profile = working_directory(&command).unwrap();
    assert_eq!(text(&profile), root.path().to_str().unwrap());
    command.env("USERPROFILE", root.path().join("gone too"));
    assert!(working_directory(&command).is_none());
}

/// The child gets the builder's variables, each once, and not the ones it removed.
#[test]
fn the_environment_is_the_builders() {
    let mut command = builder(&["x"]);
    command.env_clear();
    command.env("ONE", "1");
    command.env("TWO", "zwei ü");
    command.env("PATH", "gone");
    command.env_remove("PATH");
    let block = String::from_utf16(&environment_block(&command)).unwrap();
    assert!(block.ends_with("\0\0"), "an empty string ends the block");
    let mut entries: Vec<_> =
        block.split_terminator('\0').filter(|entry| !entry.is_empty()).collect();
    entries.sort_unstable();
    assert_eq!(entries, ["ONE=1", "TWO=zwei ü"]);
}

/// A program runs in the console with its arguments, prints to it, sees a resize, and ends with its
/// own code. Nothing answers the console here: a pane's program can start before its window can, so
/// the console must not ask for the cursor and wait.
#[test]
fn a_program_runs_in_the_console_and_ends() {
    let master = ConsoleMaster::open(SIZE).unwrap();
    master.resize(PtySize { cols: 100, ..SIZE }).unwrap();
    assert_eq!(master.get_size().unwrap().cols, 100);
    let mut reader = master.try_clone_reader().unwrap();
    let _writer = master.take_writer().unwrap();
    assert!(master.take_writer().is_err(), "the input has one owner");
    let mut child = master.spawn(&builder(&["cmd.exe", "/c", "echo con-sole& exit 7"])).unwrap();
    assert!(child.process_id().is_some());
    let output = std::thread::spawn(move || {
        let (mut seen, mut buffer) = (Vec::new(), [0; 4096]);
        loop {
            match reader.read(&mut buffer).unwrap() {
                0 => return String::from_utf8_lossy(&seen).into_owned(),
                count => {
                    seen.extend_from_slice(&buffer[..count]);
                }
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the program did not end");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.exit_code(), 7);
    assert_eq!(child.wait().unwrap().exit_code(), 7);
    // Closing the console ends its output, so the reader returns instead of waiting forever.
    drop(master);
    let output = output.join().unwrap();
    assert!(output.contains("con-sole"));
    assert!(!output.contains("\x1b[6n"), "the console waits for a cursor position: {output:?}");
}

/// A killed program ends, and a program that does not exist is reported as missing.
#[test]
fn a_program_is_killed_or_reported_missing() {
    let master = ConsoleMaster::open(SIZE).unwrap();
    let missing = master.spawn(&builder(&[r"C:\no such folder\program.exe"])).unwrap_err();
    assert_eq!(
        missing.downcast_ref::<io::Error>().map(io::Error::kind),
        Some(io::ErrorKind::NotFound)
    );
    let mut child = master.spawn(&builder(&["cmd.exe"])).unwrap();
    assert!(child.try_wait().unwrap().is_none());
    child.clone_killer().kill().unwrap();
    assert_eq!(child.wait().unwrap().exit_code(), 1);
}

/// A write that must not wait is refused whole by a pipe without the room for it, and taken once
/// the reader has made room.
#[test]
fn a_write_now_is_refused_by_a_full_pipe() {
    let (reading, writing) = pipe().unwrap();
    let mut reading = File::from(reading);
    let writing = Arc::new(File::from(writing));
    let mut write_now = write_now_to(Arc::clone(&writing));
    let room = CONSOLE_PIPE_BYTES as usize;
    (&*writing).write_all(&vec![7; room - 8]).unwrap();
    assert_eq!(write_now(b"12345678").unwrap(), 8);
    let (done, refused) = std::sync::mpsc::channel();
    let full = std::thread::spawn(move || {
        done.send(write_now(b"x").unwrap()).unwrap();
        write_now
    });
    let refused = refused.recv_timeout(Duration::from_secs(10));
    reading.read_exact(&mut vec![0; room]).unwrap();
    let mut write_now = full.join().unwrap();
    assert_eq!(refused, Ok(0), "the write waited for the reader");
    assert_eq!(write_now(b"x").unwrap(), 1);
}

/// A process that ends with the code Windows also uses for a running one has still ended.
#[test]
fn an_exit_code_that_means_running_still_ends_the_child() {
    let master = ConsoleMaster::open(SIZE).unwrap();
    let mut child = master.spawn(&builder(&["cmd.exe", "/d", "/c", "exit 259"])).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the program never ended");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.exit_code(), 259);
}

/// An extension in quotes is one extension, as Windows reads the list.
#[test]
fn a_quoted_extension_is_tried() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("tool.com"), b"").unwrap();
    let mut builder = builder(&["tool"]);
    builder.env("PATH", root.path());
    builder.env("PATHEXT", "\".COM\";.EXE");
    let found = std::path::PathBuf::from(resolve_program(&builder));
    assert!(found
        .to_string_lossy()
        .eq_ignore_ascii_case(&root.path().join("tool.com").to_string_lossy()));
}
