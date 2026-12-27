//! SonicTerm's own ConPTY pair: `portable-pty`'s pipes are private and hold only 4 KiB, so a
//! program that prints a lot would wait for the reader after every few lines.

use std::{
    ffi::{c_void, OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
    path::Path,
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use parking_lot::Mutex;
use portable_pty::{Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtySize};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0},
        System::{
            Console::{COORD, HPCON},
            Pipes::CreatePipe,
            Threading::{
                CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, GetProcessId,
                InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute,
                WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
                INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            },
        },
    },
};

use crate::conpty_runtime::{console_api, ConsoleApi};

/// Room in each pipe. The console writes a whole screen of colored text without waiting, and one
/// read can fill the reader's ring.
pub(super) const CONSOLE_PIPE_BYTES: u32 = 128 * 1024;

/// Inherit the cursor, keep rows on a resize, and accept native key records.
const CONSOLE_FLAGS: u32 = 0x1 | 0x2 | 0x4;

/// An anonymous pipe with room for [`CONSOLE_PIPE_BYTES`]: its reading and its writing end.
fn pipe() -> Result<(OwnedHandle, OwnedHandle)> {
    let (mut reading, mut writing) = (HANDLE::default(), HANDLE::default());
    // SAFETY: both handles are live locals, and no security attributes means neither is inherited.
    unsafe { CreatePipe(&mut reading, &mut writing, None, CONSOLE_PIPE_BYTES) }
        .context("create a console pipe")?;
    let own = |handle: HANDLE| {
        // SAFETY: `CreatePipe` returned this open handle to us alone.
        unsafe { OwnedHandle::from_raw_handle(handle.0) }
    };
    Ok((own(reading), own(writing)))
}

fn coord(size: PtySize) -> COORD {
    COORD { X: size.cols as i16, Y: size.rows as i16 }
}

/// An open pseudoconsole.
struct PseudoConsole {
    api: &'static ConsoleApi,
    handle: HPCON,
}

// Lifecycle: `PseudoConsole` drop closes its `handle`, which ends the console host and its clients.
impl Drop for PseudoConsole {
    fn drop(&mut self) {
        // SAFETY: `handle` came from this `api`'s create call and is closed only here.
        unsafe { (self.api.close)(self.handle) };
    }
}

/// What the master owns, in the order it is released: the console first, then the pipes.
struct Inner {
    console: PseudoConsole,
    output: File,
    input: Option<File>,
    size: PtySize,
}

/// The master end of a pane's pseudoconsole.
pub(super) struct ConsoleMaster(Arc<Mutex<Inner>>);

impl ConsoleMaster {
    /// Open a pseudoconsole of `size` with its two pipes.
    pub(super) fn open(size: PtySize) -> Result<Self> {
        let api = console_api()?;
        let (console_input, input) = pipe()?;
        let (output, console_output) = pipe()?;
        let mut handle = HPCON::default();
        // SAFETY: both pipe ends stay open for the call, and `handle` is a live local.
        unsafe {
            (api.create)(
                coord(size),
                HANDLE(console_input.as_raw_handle()),
                HANDLE(console_output.as_raw_handle()),
                CONSOLE_FLAGS,
                &mut handle,
            )
        }
        .ok()
        .context("create a pseudoconsole")?;
        // The console host has its own copies. Ours close here, so the output ends with the host.
        drop((console_input, console_output));
        Ok(Self(Arc::new(Mutex::new(Inner {
            console: PseudoConsole { api, handle },
            output: File::from(output),
            input: Some(File::from(input)),
            size,
        }))))
    }

    /// Start `builder`'s program with this console as its terminal.
    pub(super) fn spawn(&self, builder: &CommandBuilder) -> Result<ConsoleChild> {
        let inner = self.0.lock();
        let program = resolve_program(builder);
        let mut command_line = command_line(&program, builder)?;
        let program = wide(&program);
        let directory = working_directory(builder);
        let mut environment = environment_block(builder);
        let mut attributes = AttributeList::for_console(inner.console.handle)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Without these a program could inherit handles this process was redirected to, and write
        // there instead of to the console.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = attributes.as_list();
        let mut process = PROCESS_INFORMATION::default();
        let started =
            // SAFETY: every string is NUL-terminated and, like `attributes` and `startup`, outlives the call.
            unsafe {
            CreateProcessW(
                PCWSTR(program.as_ptr()),
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(environment.as_mut_ptr().cast::<c_void>()),
                directory.as_ref().map_or(PCWSTR::null(), |path| PCWSTR(path.as_ptr())),
                &startup.StartupInfo,
                &mut process,
            )
        };
        if started.is_err() {
            // When: `started` failed, the caller maps the system's own error; no text of it names a path.
            return Err(io::Error::last_os_error().into());
        }
        let process =
            // SAFETY: `CreateProcessW` returned both open handles to us alone; the thread's closes at once.
            unsafe {
            drop(OwnedHandle::from_raw_handle(process.hThread.0));
            OwnedHandle::from_raw_handle(process.hProcess.0)
        };
        Ok(ConsoleChild(process))
    }
}

impl MasterPty for ConsoleMaster {
    fn resize(&self, size: PtySize) -> Result<()> {
        let mut inner = self.0.lock();
        // SAFETY: the console stays open while `inner` is locked.
        unsafe { (inner.console.api.resize)(inner.console.handle, coord(size)) }
            .ok()
            .context("resize the pseudoconsole")?;
        inner.size = size;
        Ok(())
    }

    fn get_size(&self) -> Result<PtySize> {
        Ok(self.0.lock().size)
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>> {
        Ok(Box::new(ConsoleReader(self.0.lock().output.try_clone()?)))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>> {
        let input = self.0.lock().input.take().context("the console's input was already taken")?;
        Ok(Box::new(input))
    }
}

/// A duplicate of the output pipe. A closed console ends the output instead of failing the read.
struct ConsoleReader(File);

impl Read for ConsoleReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            other => other,
        }
    }
}

/// A program running in a console.
#[derive(Debug)]
pub(super) struct ConsoleChild(OwnedHandle);

impl ConsoleChild {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

impl ChildKiller for ConsoleChild {
    fn kill(&mut self) -> io::Result<()> {
        // SAFETY: the process handle is open for as long as `self`.
        unsafe { TerminateProcess(self.handle(), 1) }.map_err(io::Error::from)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        // Only an exhausted handle table refuses a duplicate, and the trait has no way to say so.
        Box::new(Self(self.0.try_clone().expect("duplicate a process handle")))
    }
}

impl Child for ConsoleChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut code = 0;
        // SAFETY: the process handle is open, and `code` is a live local.
        unsafe { GetExitCodeProcess(self.handle(), &mut code) }.map_err(io::Error::from)?;
        Ok((code != STILL_ACTIVE.0 as u32).then(|| ExitStatus::with_exit_code(code)))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        let waited =
            // SAFETY: the process handle is open for as long as `self`.
            unsafe { WaitForSingleObject(self.handle(), INFINITE) };
        if waited != WAIT_OBJECT_0 {
            // When: `waited` is not WAIT_OBJECT_0, the exit code would not be final.
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        // SAFETY: the process handle is open, and `code` is a live local.
        unsafe { GetExitCodeProcess(self.handle(), &mut code) }.map_err(io::Error::from)?;
        Ok(ExitStatus::with_exit_code(code))
    }

    fn process_id(&self) -> Option<u32> {
        let pid =
            // SAFETY: the process handle is open for as long as `self`.
            unsafe { GetProcessId(self.handle()) };
        (pid != 0).then_some(pid)
    }

    fn as_raw_handle(&self) -> Option<RawHandle> {
        Some(self.0.as_raw_handle())
    }
}

/// The one process attribute that makes a pseudoconsole a new program's terminal.
struct AttributeList(Vec<usize>);

impl AttributeList {
    fn for_console(console: HPCON) -> Result<Self> {
        let mut bytes = 0;
        let _ =
            // SAFETY: without a list the call only reports the size it needs, as an expected failure.
            unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut bytes) };
        ensure!(bytes > 0, "Windows states no size for a process attribute list");
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        // SAFETY: `storage` is aligned and holds at least the `bytes` the call above asked for.
        unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut bytes) }?;
        // From here on, dropping `attributes` releases the list.
        let mut attributes = Self(storage);
        // SAFETY: the list has room for this one attribute, whose value is the console handle itself.
        unsafe {
            UpdateProcThreadAttribute(
                attributes.as_list(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(console.0 as *const c_void),
                size_of::<HPCON>(),
                None,
                None,
            )
        }?;
        Ok(attributes)
    }

    fn as_list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast())
    }
}

// Lifecycle: `AttributeList` drop releases what Windows attached to its initialized list.
impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: a value exists only after its list was initialized.
        unsafe { DeleteProcThreadAttributeList(self.as_list()) };
    }
}

/// `text` as NUL-terminated UTF-16.
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The program's path: as given when it names a directory or is not found, else its first match on
/// the child's `PATH`, tried as written and then with each `PATHEXT` extension.
fn resolve_program(builder: &CommandBuilder) -> OsString {
    let Some(program) = builder.get_argv().first() else {
        // When: `program` is absent, the caller asked for the system's command interpreter.
        return builder.get_env("ComSpec").unwrap_or(OsStr::new("cmd.exe")).to_owned();
    };
    let Some(search) = builder.get_env("PATH") else {
        // When: `search` is absent, the child has no `PATH` and Windows resolves `program` itself.
        return program.clone();
    };
    let extensions = builder.get_env("PATHEXT").unwrap_or(OsStr::new(".EXE")).to_string_lossy();
    for folder in std::env::split_paths(search) {
        let candidate = folder.join(program);
        if candidate.exists() {
            // When: `candidate` exists as written, no extension is tried.
            return candidate.into_os_string();
        }
        for extension in extensions.split(';').filter_map(|entry| entry.strip_prefix('.')) {
            let candidate = candidate.with_extension(extension);
            if candidate.exists() {
                // When: `candidate` exists with this extension, later folders cannot win.
                return candidate.into_os_string();
            }
        }
    }
    program.clone()
}

/// The command line that `CommandLineToArgvW` splits back into the program and its arguments.
fn command_line(program: &OsStr, builder: &CommandBuilder) -> Result<Vec<u16>> {
    let mut line = Vec::new();
    append_quoted(program, &mut line);
    for argument in builder.get_argv().iter().skip(1) {
        ensure!(!argument.encode_wide().any(|unit| unit == 0), "an argument holds a NUL");
        line.push(u16::from(b' '));
        append_quoted(argument, &mut line);
    }
    line.push(0);
    Ok(line)
}

/// Append one argument. Backslashes are special only before a quote, where each one is doubled.
fn append_quoted(argument: &OsStr, line: &mut Vec<u16>) {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let special = |unit: u16| matches!(unit, 0x09 | 0x0a | 0x0b | 0x20 | QUOTE);
    if !argument.is_empty() && !argument.encode_wide().any(special) {
        // When: `argument` holds nothing special, it stands for itself.
        line.extend(argument.encode_wide());
        return;
    }
    line.push(QUOTE);
    let mut backslashes = 0;
    for unit in argument.encode_wide() {
        if unit == BACKSLASH {
            backslashes += 1;
        } else {
            // When: `unit` is not BACKSLASH, only a quote gives the backslashes before it a meaning.
            if unit == QUOTE {
                line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
            }
            backslashes = 0;
        }
        line.push(unit);
    }
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    line.push(QUOTE);
}

/// The child's directory: the one asked for, else the user's profile, else this process's own.
fn working_directory(builder: &CommandBuilder) -> Option<Vec<u16>> {
    let asked = builder.get_cwd().map(OsString::as_os_str);
    let directory = [asked, builder.get_env("USERPROFILE")]
        .into_iter()
        .flatten()
        .find(|path| Path::new(path).is_dir())?;
    Some(wide(std::path::absolute(directory).unwrap_or_else(|_| directory.into()).as_os_str()))
}

/// The child's whole environment as `NAME=value` strings, each and the block ended by a NUL.
fn environment_block(builder: &CommandBuilder) -> Vec<u16> {
    let mut block = Vec::new();
    let mut append = |name: &OsStr, value: &OsStr| {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide().chain([0]));
    };
    for (name, value) in builder.iter_full_env_as_str() {
        append(name.as_ref(), value.as_ref());
    }
    // The builder lists only valid Unicode; a variable that is not is still the child's.
    for (name, _) in std::env::vars_os() {
        if let Some(value) = builder.get_env(&name) {
            if name.to_str().is_none() || value.to_str().is_none() {
                append(&name, value);
            }
        }
    }
    block.push(0);
    block
}

#[cfg(test)]
#[path = "pty_console_tests.rs"]
mod pty_console_tests;
