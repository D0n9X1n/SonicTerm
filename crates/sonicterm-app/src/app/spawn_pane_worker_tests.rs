//! Turns of the VT worker on the PTY reader's thread. A real child supplies the chunks, because only the
//! reader makes them.

use super::super::spawn_pane_tests::pane_and_worker_handles;
use super::*;
use crate::app::pty_test_support::isolated;
use sonicterm_io::pty::{CommandSpawn, ShellSpawnOpts};

const DEADLINE: Duration = Duration::from_secs(30);

/// A pane whose child runs `script`, with no worker yet.
fn pane_running(script: &str) -> PaneState {
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: std::env::temp_dir(),
    };
    let (mut pane, _) = pane_and_worker_handles();
    pane.pty = Some(
        PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("start sh"),
    );
    pane
}

/// The text of the pane's first visible row.
fn first_row(pane: &PaneState) -> String {
    let parser = pane.parser.lock();
    let text: String = parser.grid().row(0).iter().map(|cell| cell.ch).collect();
    text.trim_end().to_owned()
}

/// Output must be parsed in the order it was read. The reader may parse a chunk only when nothing older is
/// queued and no turn is running, and must queue it in every other case.
#[test]
fn the_reader_parses_only_when_nothing_older_is_left() {
    if isolated() {
        return;
    }
    let pane = pane_running("printf hello; sleep 30");
    let pty = pane.pty.as_ref().unwrap();
    let chunk = pty.out_rx.recv_timeout(DEADLINE).expect("the child prints");
    let shared =
        Arc::new(Mutex::new(Some(VtWorker::for_pane(7, &pane, pty, None, |_: Vec<u8>| {}))));
    let (moved, wakes) = crossbeam_channel::bounded(1);

    let chunk = parse_inline(&shared, &moved, chunk, &|| false).expect("an older chunk is queued");
    let running = shared.lock();
    let chunk = parse_inline(&shared, &moved, chunk, &|| true).expect("a turn is running");
    drop(running);
    let reading = pane.parser.lock();
    let chunk = parse_inline(&shared, &moved, chunk, &|| true).expect("the screen is being read");
    drop(reading);
    assert_eq!((first_row(&pane).as_str(), wakes.len()), ("", 0));

    assert!(parse_inline(&shared, &moved, chunk, &|| true).is_none());
    assert_eq!((first_row(&pane).as_str(), wakes.len()), ("hello", 1));
}

/// A few bytes can complete an image whose decoding takes long. The reader must leave them to the worker's
/// thread and keep emptying the pipe.
#[test]
fn a_short_end_of_a_long_payload_goes_to_the_queue() {
    if isolated() {
        return;
    }
    let pane = pane_running("printf hello; sleep 30");
    let pty = pane.pty.as_ref().unwrap();
    let chunk = pty.out_rx.recv_timeout(DEADLINE).expect("the child prints");
    let worker = VtWorker::for_pane(7, &pane, pty, None, |_: Vec<u8>| {});
    let shared = Arc::new(Mutex::new(Some(worker)));
    let (moved, _wakes) = crossbeam_channel::bounded(1);
    // The first part of a kitty image, whose next part may be the last.
    pane.parser.lock().advance(b"\x1b_Ga=T,f=100,m=1;iVBORw0KGgo=\x1b\\");
    assert!(pane.parser.lock().payload_open());
    let chunk = parse_inline(&shared, &moved, chunk, &|| true).expect("an image is still arriving");
    pane.parser.lock().advance(b"\x1b_Gm=0;AAAA\x1b\\");
    assert!(!pane.parser.lock().payload_open());
    // A clipboard packet of either protocol, whose terminator alone hands over all of it.
    let mut chunk = chunk;
    for packet in [&b"\x1b]52;c;aGVs"[..], b"\x1b]5522;type=wdata:mime=dGV4dC9wbGFpbg==;aGVs"] {
        pane.parser.lock().advance(packet);
        chunk = parse_inline(&shared, &moved, chunk, &|| true).expect("a packet is still arriving");
        pane.parser.lock().advance(b"\x1b\\");
        assert!(!pane.parser.lock().payload_open());
    }
    assert!(parse_inline(&shared, &moved, chunk, &|| true).is_none());
}

/// A clipboard write of several packets is handed over whole by a last one of a few bytes. The two chunks come
/// from two children, so that no turn can find both in one queue.
#[test]
fn an_open_clipboard_write_leaves_the_reader_out() {
    if isolated() {
        return;
    }
    let pane = pane_running("printf '\\033]5522;type=write\\033\\\\'; sleep 30");
    let other = pane_running("printf hello; sleep 30");
    let output =
        |pane: &PaneState| pane.pty.as_ref().unwrap().out_rx.recv_timeout(DEADLINE).unwrap();
    let mut worker =
        VtWorker::for_pane(7, &pane, pane.pty.as_ref().unwrap(), None, |_: Vec<u8>| {});
    worker.parse(output(&pane), false);
    assert!(worker.handles.clipboard_open());
    let shared = Arc::new(Mutex::new(Some(worker)));
    let (moved, _wakes) = crossbeam_channel::bounded(1);
    assert!(parse_inline(&shared, &moved, output(&other), &|| true).is_some());
}

/// A turn on the reader moves the deadlines the worker's thread sleeps until. A timeout from before it must
/// not end the new quiet wait, and the next one must publish the output.
#[test]
fn a_reader_turn_restarts_the_quiet_wait() {
    if isolated() {
        return;
    }
    let pane = pane_running("printf hello; sleep 30");
    let pty = pane.pty.as_ref().unwrap();
    let chunk = pty.out_rx.recv_timeout(DEADLINE).expect("the child prints");
    let worker = VtWorker::for_pane(7, &pane, pty, None, |_: Vec<u8>| {});
    assert!(worker.wait(Instant::now()) >= PANE_IDLE_WAIT);
    let shared = Arc::new(Mutex::new(Some(worker)));
    let (moved, _wakes) = crossbeam_channel::bounded(1);
    assert!(parse_inline(&shared, &moved, chunk, &|| true).is_none());
    let mut worker = shared.lock().take().unwrap();
    assert!(worker.flush.pending);
    assert!(worker.wait(Instant::now()) <= crate::app::PTY_REDRAW_QUIESCENT);
    assert_eq!(worker.serve(true), Next::Wait);
    assert!(worker.flush.pending, "the old timeout decides nothing");
    assert_eq!(worker.serve(true), Next::Wait);
    assert!(!worker.flush.pending);
}

/// A program's last words can still be on their way when its exit is seen. The pane is told only after the
/// whole grace, however often other deadlines wake the worker meanwhile, and output starts it again.
#[test]
fn an_exit_waits_for_the_last_output() {
    if isolated() {
        return;
    }
    let pane = pane_running("printf hello; sleep 30");
    let pty = pane.pty.as_ref().unwrap();
    let mut worker = VtWorker::for_pane(7, &pane, pty, None, |_: Vec<u8>| {});
    let chunk = pty.out_rx.recv_timeout(DEADLINE).expect("the child prints");
    let gone = Instant::now();
    assert!(!worker.exit_due(gone + EXIT_LIMIT * 2), "a running program is not over");
    worker.gone_since = Some(gone);
    // The chunk is out of the queue and not parsed, as while the reader holds one. The exit message would
    // land in front of it.
    assert!(!worker.exit_due(gone + EXIT_LIMIT * 2), "however long it is held");
    worker.parse(chunk, false);
    worker.last_output = gone;
    assert!(worker.wait(gone) <= EXIT_GRACE);
    assert!(!worker.exit_due(gone + EXIT_GRACE / 4), "another deadline woke the worker early");
    worker.last_output = gone + EXIT_GRACE / 2;
    assert!(!worker.exit_due(gone + EXIT_GRACE), "output came after the first sighting");
    assert!(worker.exit_due(gone + EXIT_GRACE * 3 / 2));
}

/// A program left behind in the same console can print for as long as it likes. The pane must still learn that
/// the one it was opened for has ended.
#[test]
fn another_programs_output_delays_the_exit_only_so_long() {
    if isolated() {
        return;
    }
    let pane = pane_running("sleep 30");
    let pty = pane.pty.as_ref().unwrap();
    let mut worker = VtWorker::for_pane(7, &pane, pty, None, |_: Vec<u8>| {});
    let gone = Instant::now();
    worker.gone_since = Some(gone);
    let step = EXIT_GRACE / 2;
    let told = (0..1000).find(|count| {
        worker.last_output = gone + step * *count;
        worker.exit_due(gone + step * *count)
    });
    assert_eq!(told.map(|count| step * count), Some(EXIT_LIMIT));
}

/// Scrolling wakes the worker again and again, so it may never sleep for a whole grace. The exit must be due
/// after such a wake too.
#[test]
fn an_exit_is_reported_while_other_events_keep_the_worker_awake() {
    if isolated() {
        return;
    }
    let pane = pane_running("sleep 30");
    let pty = pane.pty.as_ref().unwrap();
    let mut worker = VtWorker::for_pane(7, &pane, pty, None, |_: Vec<u8>| {});
    let gone = Instant::now();
    (worker.gone_since, worker.last_output) = (Some(gone), gone);
    let told = std::iter::repeat_with(|| {
        // `false` is what the thread passes after a wake: the wait did not end in silence.
        std::thread::sleep(EXIT_GRACE / 4);
        worker.serve(false)
    });
    assert!(told.take(1000).any(|next| next == Next::Exit));
    assert!(gone.elapsed() >= EXIT_GRACE);
}

/// Once the program has ended, the worker is gone while the reader may still hold its entry.
#[test]
fn an_ended_worker_takes_nothing() {
    if isolated() {
        return;
    }
    let pane = pane_running("printf hello; sleep 30");
    let chunk = pane.pty.as_ref().unwrap().out_rx.recv_timeout(DEADLINE).expect("output");
    let shared: Shared<fn(Vec<u8>)> = Arc::new(Mutex::new(None));
    let (moved, wakes) = crossbeam_channel::bounded(1);
    assert!(parse_inline(&shared, &moved, chunk, &|| true).is_some());
    assert!(wakes.is_empty());
}

/// Short writes go to the reader's turns and long ones through the queue. However the two mix, every line
/// must arrive once and in order, and the program's last output before its exit must be there too.
#[test]
fn mixed_short_and_long_writes_stay_in_order() {
    if isolated() {
        return;
    }
    const LINES: usize = 3000;
    let script = format!(
        "i=0; while [ $i -lt {LINES} ]; do echo line $i; i=$((i+1)); \
         [ $((i % 500)) -eq 0 ] && head -c 20000 /dev/zero | tr '\\0' '\\r'; done; printf end"
    );
    let pane = pane_running(&script);
    pane.parser.lock().grid_mut().set_scrollback_limit(LINES);
    spawn_pane_workers(7, &pane, None, "test-vt-loop");
    let deadline = Instant::now() + DEADLINE;
    let text = |row: &sonicterm_grid::grid::Row| {
        row.iter().map(|cell| cell.ch).collect::<String>().trim_end().to_owned()
    };
    loop {
        let parser = pane.parser.lock();
        let grid = parser.grid();
        let rows: Vec<String> = grid
            .scrollback_iter()
            .chain((0..grid.rows).map(|row| grid.row(row)))
            .map(text)
            .collect();
        drop(parser);
        if rows.iter().any(|row| row == "end") {
            let lines: Vec<_> = rows.into_iter().filter(|row| row.starts_with("line")).collect();
            let expected: Vec<_> = (0..LINES).map(|number| format!("line {number}")).collect();
            assert_eq!(lines, expected);
            return;
        }
        assert!(Instant::now() < deadline, "the output did not arrive");
        std::thread::sleep(Duration::from_millis(5));
    }
}
