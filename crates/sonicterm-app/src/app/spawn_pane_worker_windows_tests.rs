//! The end of a console program's output on Windows, where the PTY stays open after the program has ended.

use super::super::spawn_pane_tests::pane_and_worker_handles;
use super::*;
use crate::app::pty_test_support::isolated;
use sonicterm_io::pty::{CommandSpawn, ShellSpawnOpts};

/// The exit is noticed by asking, not by the end of the output, so a program that prints and ends at once
/// races its own last lines. All of them must reach the screen.
#[test]
fn the_last_lines_before_an_exit_are_shown() {
    if isolated() {
        return;
    }
    const LINES: usize = 400;
    let spawn = CommandSpawn {
        program: std::env::var_os("ComSpec").expect("Windows names its command interpreter"),
        args: vec![
            "/d".into(),
            "/c".into(),
            format!("for /L %i in (1,1,{LINES}) do @echo line %i").into(),
        ],
        cwd: std::env::temp_dir(),
    };
    for round in 0..3 {
        let (mut pane, _) = pane_and_worker_handles();
        pane.parser.lock().grid_mut().set_scrollback_limit(LINES * 2);
        let pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
        pane.pty = Some(pty.expect("start the command interpreter"));
        spawn_pane_workers(7, &pane, None, "test-vt-loop");
        let deadline = Instant::now() + Duration::from_secs(30);
        let expected: Vec<_> = (1..=LINES).map(|number| format!("line {number}")).collect();
        loop {
            let parser = pane.parser.lock();
            let grid = parser.grid();
            let rows = grid.scrollback_iter().chain((0..grid.rows).map(|row| grid.row(row)));
            let lines: Vec<String> = rows
                .map(|row| row.iter().map(|cell| cell.ch).collect::<String>().trim_end().to_owned())
                .filter(|text| text.starts_with("line "))
                .collect();
            drop(parser);
            if lines == expected {
                break;
            }
            let last = lines.last();
            assert!(Instant::now() < deadline, "round {round}: {} lines, {last:?}", lines.len());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
