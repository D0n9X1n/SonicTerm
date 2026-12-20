//! A single PTY writer interleaves indexed input echoes with a bounded scrolling stream.

use sonicterm_grid::grid::Grid;
use std::io::{self, Read, Write};

// The first two rows hold the echo and the completed block number. Only rows three and below scroll.
pub(crate) const START: &[u8] = b"\x1b[2J\x1b[3;r\x1b[Hperf$ \x1b[999;1H";
const LINES: usize = 256;
pub(crate) const BLOCK_BYTES: u64 = 3 * LINES as u64;
const FLOOD: &[u8] = &{
    let mut block = [0; LINES * 3];
    let mut offset = 0;
    while offset < block.len() {
        block[offset] = b'y';
        block[offset + 1] = b'\r';
        block[offset + 2] = b'\n';
        offset += 3;
    }
    block
};

/// The marker follows the bytes it counts; an incomplete marker is not a parsed block.
pub(super) fn write_block(
    out: &mut impl Write,
    block: u64,
    input: Option<(u32, u8)>,
) -> io::Result<()> {
    if let Some((index, byte)) = input {
        // When: input differs from the injected stream, stop instead of manufacturing a matching echo.
        if index >= 600 || crate::record::typed_character(index) != char::from(byte) {
            return Err(io::Error::other("out-of-order duplex input"));
        }
        write!(out, "\x1b[H\x1b[2K{index:03}:{}!\x1b[999;1H", char::from(byte))?;
    }
    out.write_all(FLOOD)?;
    write!(out, "\x1b[2;1H\x1b[2K{block:010}!\x1b[999;1H")?;
    out.flush()
}

pub(crate) fn echo_matches(grid: &Grid, index: u32, character: char) -> bool {
    let row = grid.row(0);
    row.get(5).is_some_and(|cell| cell.ch == '!')
        && row.get(4).is_some_and(|cell| cell.ch == character)
        && row.get(3).is_some_and(|cell| cell.ch == ':')
        && digits(grid, 0, 3) == Some(u64::from(index))
}

fn digits(grid: &Grid, row: u16, count: usize) -> Option<u64> {
    (0..count).try_fold(0_u64, |value, col| {
        Some(value * 10 + u64::from(grid.row(row).get(col)?.ch.to_digit(10)?))
    })
}

pub(crate) fn load_bytes(grid: &Grid) -> Option<u64> {
    if grid.rows < 4 || grid.cols < 12 || grid.row(1).get(10)?.ch != '!' {
        return None;
    }
    digits(grid, 1, 10)?.checked_mul(BLOCK_BYTES)
}

/// Only the scratch-local symlink installed by the harness can launch the POSIX foreground writer.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn bound_role() -> bool {
    use std::path::{Component, PathBuf};
    let Some(program) = std::env::args_os().next().map(PathBuf::from) else { return false };
    // macOS can report the invocation symlink as current_exe. Only accept a direct link to the
    // canonical executable, not a second alias which could be retargeted independently.
    let Ok(executable) = std::env::current_exe().and_then(|path| path.canonicalize()) else {
        return false;
    };
    program.is_absolute()
        && program.ends_with("workload/matrix-duplex")
        && !program.components().any(|part| part == Component::ParentDir)
        && program
            .parent()
            .and_then(|dir| dir.parent())
            .and_then(|root| root.canonicalize().ok())
            .is_some_and(|root| {
                std::env::temp_dir().canonicalize().is_ok_and(|temp| root.starts_with(temp))
            })
        && std::fs::read_link(program).is_ok_and(|target| target == executable)
}

/// Run only in the managed foreground role. Its PTY session owns the blocking reader's lifetime.
pub(crate) fn run(out: &mut impl Write) -> io::Result<()> {
    #[cfg(windows)]
    configure_console()?;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new().name("matrix-input".into()).spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut byte = [0];
        while stdin.read_exact(&mut byte).is_ok() && send.send(byte[0]).is_ok() {}
    })?;
    out.write_all(START)?;
    let mut index = 0;
    for block in 1..=9_999_999_999 {
        let input = match receive.try_recv() {
            Ok(byte) => {
                let sample = (index, byte);
                index += 1;
                Some(sample)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err(io::ErrorKind::UnexpectedEof.into())
            }
        };
        write_block(out, block, input)?;
    }
    Err(io::Error::other("duplex block number exhausted"))
}

#[cfg(windows)]
fn configure_console() -> io::Result<()> {
    use windows::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, CONSOLE_MODE, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    // SAFETY: GetStdHandle borrows this role's console handles. Each mode points to writable local storage.
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE)?;
        let output = GetStdHandle(STD_OUTPUT_HANDLE)?;
        let mut mode = CONSOLE_MODE::default();
        GetConsoleMode(input, &mut mode)?;
        SetConsoleMode(input, mode & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT))?;
        GetConsoleMode(output, &mut mode)?;
        SetConsoleMode(output, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "workload_duplex_tests.rs"]
mod workload_duplex_tests;
