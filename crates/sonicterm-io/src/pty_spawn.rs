use super::*;

fn apply_child_cwd(builder: &mut CommandBuilder, explicit: Option<&Path>, home: Option<&Path>) {
    if let Some(cwd) = explicit.filter(|cwd| cwd.is_dir()) {
        builder.cwd(cwd);
    } else if let Some(home) = home.filter(|home| !home.as_os_str().is_empty()) {
        // When: `home` exists but no valid explicit directory does, use it as the child fallback.
        builder.cwd(home);
    }
}

/// The home a shell starts in without a usable explicit directory: `HOME` when set and not empty,
/// else on Unix the account's home from its passwd record; `None` means no cwd override.
fn home_fallback() -> Option<PathBuf> {
    #[cfg(unix)]
    let passwd = crate::pty::passwd_home;
    #[cfg(not(unix))]
    let passwd = || None;
    home_fallback_from(std::env::var_os("HOME"), passwd)
}

/// [`home_fallback`] from the read `home` variable and the `passwd` lookup, tried only when
/// `home` is unset or empty.
fn home_fallback_from(
    home: Option<std::ffi::OsString>,
    passwd: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    home.filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(passwd)
        .filter(|home| !home.as_os_str().is_empty())
}

/// Map a native spawn failure to a fixed reason; `portable-pty`'s text names paths and is not forwarded.
fn sanitize_spawn_error(program: &std::ffi::OsStr, error: &anyhow::Error) -> CommandSpawnError {
    let native = error.downcast_ref::<std::io::Error>();
    #[cfg(unix)]
    if native.and_then(std::io::Error::raw_os_error)
        == Some(crate::pty::pty_direct_exec::REFUSED_ERRNO)
    {
        // When: the errno is `REFUSED_ERRNO`, the child refused to run with descriptors it could
        // not close, which is said as it is.
        let reason = crate::pty::pty_direct_exec::UNSAFE_DESCRIPTORS;
        return CommandSpawnError::Spawn {
            program: crate::command_resolve::display_name(program),
            reason,
        };
    }
    let reason = match native.map(std::io::Error::kind) {
        Some(std::io::ErrorKind::NotFound) => "the program or its interpreter was not found",
        Some(std::io::ErrorKind::PermissionDenied) => "permission denied",
        _ => "the operating system refused to start it",
    };
    CommandSpawnError::Spawn { program: crate::command_resolve::display_name(program), reason }
}

impl PtyHandle {
    /// Spawn the user's default shell.
    ///
    /// `opts.clean_e2e=true` suppresses shell startup banner/profile and
    /// emits clean-mode args (PowerShell `-NoLogo -NoProfile`, bash
    /// `--norc --noprofile`, zsh `-f`). E2E gates pass `true`; the
    /// production app passes `ShellSpawnOpts::default()` to preserve
    /// interactive behavior.
    pub fn spawn_default_shell(cols: u16, rows: u16, opts: ShellSpawnOpts) -> Result<Self> {
        let shell = resolve_spawn_shell(opts.shell.as_deref());
        let args = shell_startup_args(&shell, opts.clone());
        Self::spawn_with_args_and_opts(&shell, &args, cols, rows, opts)
    }

    /// Spawn `cmd` (may include arguments via shell-style splitting handled
    /// upstream — we expect a single program path here for simplicity).
    pub fn spawn(cmd: &str, cols: u16, rows: u16) -> Result<Self> {
        Self::spawn_with_args(cmd, &[], cols, rows)
    }

    /// Internal: spawn `cmd` with `args`. The public `spawn` + `spawn_default_shell`
    /// converge here so opts-derived args (e.g. `-NoLogo -NoProfile` for
    /// PowerShell clean_e2e) reach `CommandBuilder` consistently.
    ///
    /// Also `pub` (doc-hidden) so integration tests can spawn shells with
    /// args (e.g. `bash -c "trap '' HUP; exec cat"` for the LM-007
    /// regression test) without re-implementing the whole pipeline.
    #[doc(hidden)]
    pub fn spawn_with_args(cmd: &str, args: &[String], cols: u16, rows: u16) -> Result<Self> {
        Self::spawn_with_args_and_opts(cmd, args, cols, rows, ShellSpawnOpts::default())
    }

    /// Internal: spawn `cmd` with `args` and explicit environment options.
    #[doc(hidden)]
    pub fn spawn_with_args_and_opts(
        cmd: &str,
        args: &[String],
        cols: u16,
        rows: u16,
        opts: ShellSpawnOpts,
    ) -> Result<Self> {
        let mut builder = CommandBuilder::new(cmd);
        for a in args {
            builder.arg(a);
        }
        apply_clean_e2e_environment(&mut builder, opts.clean_e2e);
        let home = home_fallback();
        apply_child_cwd(&mut builder, opts.cwd.as_deref(), home.as_deref());
        apply_child_pty_env(&mut builder, &opts.term_program);
        apply_extra_env(&mut builder, &opts.extra_env);
        Self::spawn_built(Launch::Builder(builder), cmd.to_string(), cols, rows, &opts)
    }

    /// Run a launcher's program directly in a new PTY, with no shell.
    ///
    /// `opts.extra_env` applies too. SonicTerm resolves `spawn.program` itself (see [`CommandSpawn`]) and
    /// hands `portable-pty` an absolute path, so no later layer searches a
    /// path relative to the child's cwd. `spawn.cwd` must be an absolute,
    /// existing directory; the spawn never substitutes a home directory and
    /// never falls back to a shell. Only `opts.term_program` and
    /// `opts.diagnostic_timestamps` and `opts.input_seen` apply; the shell, cwd and clean-startup
    /// options describe shells and are ignored.
    ///
    /// Errors are [`CommandSpawnError`] values whose messages name only the
    /// program's file name and the failing rule.
    pub fn spawn_command(
        spawn: &CommandSpawn,
        cols: u16,
        rows: u16,
        opts: &ShellSpawnOpts,
    ) -> std::result::Result<Self, CommandSpawnError> {
        // One snapshot of the app's environment, bytes and all, is the only read of it the launch
        // makes on Unix: the program is found on its PATH and gets it with the launch's own
        // changes, so a concurrent change to the environment can never pair one PATH's program
        // with another PATH. portable-pty's builder would read the environment again (every
        // constructor does), so a Unix launch never makes one.
        #[cfg(unix)]
        let mut env = EnvSnapshot::read();
        #[cfg(all(unix, test))]
        AFTER_SNAPSHOT.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
        #[cfg(unix)]
        let path_var = env.value("PATH").map(std::ffi::OsStr::to_os_string);
        #[cfg(not(unix))]
        let path_var = crate::command_resolve::process_path_var();
        let resolved = crate::command_resolve::resolve_program(
            &spawn.program,
            &spawn.cwd,
            path_var.as_deref(),
        )?;
        let program_path = resolved.to_string_lossy().into_owned();
        // On Unix the program is started by `execve` alone, so libc never retries it through a
        // shell; Windows has no such retry.
        #[cfg(unix)]
        let launch = {
            child_pty_env_into(&mut env, &opts.term_program);
            extra_env_into(&mut env, &opts.extra_env);
            if env.value("SHELL").is_none() {
                // With no `SHELL` in the snapshot, it is set as portable-pty sets it.
                env.set("SHELL", &passwd_default_shell());
            }
            Launch::Direct(DirectLaunch {
                program: &resolved,
                args: &spawn.args,
                cwd: &spawn.cwd,
                env: env.0,
            })
        };
        #[cfg(not(unix))]
        let launch = {
            let mut builder = CommandBuilder::new(resolved.as_os_str());
            for arg in &spawn.args {
                builder.arg(arg);
            }
            builder.cwd(&spawn.cwd);
            apply_child_pty_env(&mut builder, &opts.term_program);
            apply_extra_env(&mut builder, &opts.extra_env);
            Launch::Builder(builder)
        };
        Self::spawn_built(launch, program_path, cols, rows, opts)
            .map_err(|error| sanitize_spawn_error(&spawn.program, &error))
    }

    /// Open a PTY, start `launch` on it, and wire the reader, writer and teardown; of `opts`, only
    /// `diagnostic_timestamps` and `input_seen` are read here.
    fn spawn_built(
        launch: Launch<'_>,
        program_path: String,
        cols: u16,
        rows: u16,
        opts: &ShellSpawnOpts,
    ) -> Result<Self> {
        let diagnostic_timestamps = opts.diagnostic_timestamps;
        #[cfg(windows)]
        crate::conpty_runtime::ensure_ready()?;
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;

        let child = match launch {
            #[cfg(unix)]
            Launch::Direct(direct) => {
                // When: `launch` is a launcher's program, `execve` alone starts it.
                crate::pty::pty_direct_exec::spawn_direct(
                    &*pair.master,
                    direct.program,
                    direct.args,
                    direct.cwd,
                    &direct.env,
                )?
            }
            Launch::Builder(builder) => {
                // A shell, or any launch on Windows: portable-pty starts it.
                pair.slave.spawn_command(builder)?
            }
            #[cfg(not(unix))]
            Launch::_Unused(never, _) => {
                // When: `launch` is `_Unused`, which holds an `Infallible` and is never made.
                match never {}
            }
        };
        drop(pair.slave);

        let master = pair.master;
        #[cfg(unix)]
        let unix_session_id = child.process_id();
        #[cfg(not(unix))]
        let unix_session_id = None;
        let completion = PtyCompletion::new();
        let (mut reader, reader_permit) = NativeValue::new(master.try_clone_reader()?);
        reader.phase = Some((completion.clone(), READER_PHASE));
        #[cfg(windows)]
        let (mut drain_reader, drain_permit) = NativeValue::new(master.try_clone_reader()?);
        #[cfg(windows)]
        {
            drain_reader.phase = Some((completion.clone(), DRAIN_PHASE));
        }
        let (mut writer, writer_permit) = NativeValue::new(pty_writer(&*master)?);
        writer.phase = Some((completion.clone(), WRITER_PHASE));
        let (mut master, master_permit) = NativeValue::new(master);
        master.phase = Some((completion.clone(), MASTER_PHASE));
        let master = Arc::new(Mutex::new(Some(master)));
        let child = Arc::new(Mutex::new(ChildState::new(child, unix_session_id)));
        // Captured once while the child is unreaped and its custody lock is held.
        let (process_identity, exit_observed) = {
            let state = child.lock();
            (capture_process_identity(&state), state.exit_observed.clone())
        };
        #[cfg(windows)]
        let permit_slots = vec![
            child.lock().child.as_ref().expect("owned child").permits.clone(),
            master_permit.clone(),
            master_permit,
            reader_permit,
            drain_permit,
            writer_permit,
            Arc::new(Mutex::new(PermitCustody::default())),
            Arc::new(Mutex::new(PermitCustody::default())),
        ];
        #[cfg(not(windows))]
        let permit_slots = vec![master_permit, reader_permit, writer_permit];

        let (out_tx, out_rx) = pty_output_channel();
        let (in_tx, in_rx) = pty_input_channel();
        let (reader_cancel, reader_cancel_rx) = crossbeam_channel::bounded(1);
        let (writer_cancel, writer_cancel_rx) = crossbeam_channel::bounded(1);

        // Reader thread: pty -> out_rx.
        let output_meter = Arc::new(QueuedOutputMeter::default());
        let reader_thread = spawn_reader_thread(
            Box::new(reader),
            out_tx,
            reader_cancel_rx,
            output_meter.clone(),
            diagnostic_timestamps,
        );
        // Writer thread: in_rx -> pty.
        let queued_input_bytes = Arc::new(AtomicUsize::new(0));
        let writer_progress = Arc::new(PtyWriterProgress::with_input_seen(opts.input_seen.clone()));
        let (replies, reply_reader) = reply_spool();
        let sensitive_tx = reply_reader.sensitive_sender();
        let writer_thread = spawn_writer_thread(
            Box::new(writer),
            in_rx,
            writer_cancel_rx,
            queued_input_bytes.clone(),
            writer_progress.clone(),
            reply_reader,
        );

        let resize_master = master.clone();
        // Callers re-apply geometry on every tab activation, and each native
        // call is a ConPTY reflow or SIGWINCH, so unchanged sizes are skipped.
        let resize = resize_callback(Box::new(move |cols: u16, rows: u16| {
            let master = resize_master
                .try_lock_for(PTY_IO_SHUTDOWN_TIMEOUT)
                .ok_or_else(|| anyhow::anyhow!("PTY master custody is busy"))?;
            let native = master
                .as_ref()
                .and_then(|master| master.value.as_ref())
                .ok_or_else(|| anyhow::anyhow!("PTY master is closing"))?;
            native.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
            Ok(())
        }));
        {
            let mut workers = completion.0.workers.lock();
            workers.reader = Some(reader_thread);
            workers.writer = Some(writer_thread);
        }

        Ok(Self {
            out_rx,
            in_tx,
            queued_input_bytes,
            writer_progress: writer_progress.clone(),
            replies: replies.clone(),
            sensitive_tx,
            incarnation: next_pty_incarnation(),
            resize,
            teardown: Some(PtyTeardown {
                reader_cancel,
                writer_cancel,
                child,
                exit_observed,
                writer_progress,
                replies,
                master,
                #[cfg(windows)]
                conpty_drain_reader: Arc::new(Mutex::new(Some(drain_reader))),
                #[cfg(windows)]
                cancel_targets: std::array::from_fn(|_| Arc::new(Mutex::new(None))),
                permit_slots,
                permits_installed: false,
                resize: None,
                completion,
                spawner: Arc::new(ThreadWorkerSpawner),
                fallback_duplicate: None,
                direct_drop: true,
                pass_failed: false,
            }),
            shell_program_path: program_path,
            output_meter,
            process_identity,
        })
    }
}

/// What a spawn starts: portable-pty's builder, or on Unix a program started by `execve` alone.
pub(super) enum Launch<'a> {
    /// A shell, or any launch on Windows.
    Builder(CommandBuilder),
    /// A launcher's program on Unix.
    #[cfg(unix)]
    Direct(DirectLaunch<'a>),
    /// Holds the lifetime where no variant borrows; never made.
    #[cfg(not(unix))]
    _Unused(std::convert::Infallible, std::marker::PhantomData<&'a ()>),
}

/// A program started by `execve` alone: its resolved path, its arguments, its folder and its
/// whole environment, in order.
#[cfg(unix)]
pub(super) struct DirectLaunch<'a> {
    program: &'a Path,
    args: &'a [std::ffi::OsString],
    cwd: &'a Path,
    /// The snapshot of the app's environment with the launch's changes.
    env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

/// A direct launch's environment: the one snapshot of the app's, in order, changed in place.
#[cfg(unix)]
pub(super) struct EnvSnapshot(pub(super) Vec<(std::ffi::OsString, std::ffi::OsString)>);

#[cfg(unix)]
impl EnvSnapshot {
    /// Read the app's whole environment once.
    fn read() -> Self {
        #[cfg(test)]
        if let Some(entries) = READ_ENV.with_borrow(|read| read.as_ref().map(|read| read())) {
            // When: a test gave its own reader, that is the environment read.
            return Self(entries);
        }
        Self(read_raw_env())
    }
}

/// The one raw enumeration of the app's environment a launch makes; tests count each one read.
#[cfg(unix)]
fn read_raw_env() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    CountedEnv::new(std::env::vars_os()).collect()
}

/// An enumeration of the environment that tests count once, when its first entry is read.
#[cfg(unix)]
struct CountedEnv<I> {
    entries: I,
    started: bool,
}

#[cfg(unix)]
impl<I> CountedEnv<I> {
    fn new(entries: I) -> Self {
        Self { entries, started: false }
    }
}

#[cfg(unix)]
impl<I: Iterator> Iterator for CountedEnv<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<I::Item> {
        if !self.started {
            // The first read begins the enumeration, which tests count.
            self.started = true;
            #[cfg(test)]
            RAW_ENV_READS.set(RAW_ENV_READS.get() + 1);
        }
        self.entries.next()
    }
}

#[cfg(unix)]
impl ChildEnv for EnvSnapshot {
    fn value(&self, name: &str) -> Option<&std::ffi::OsStr> {
        self.0.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_os_str())
    }
    fn set(&mut self, name: &str, value: &str) {
        if let Some(entry) = self.0.iter_mut().find(|(key, _)| key == name) {
            entry.1 = value.into();
        } else {
            // When: `name` is not set yet, it is added at the end.
            self.0.push((name.into(), value.into()));
        }
    }
    fn remove(&mut self, name: &str) {
        self.0.retain(|(key, _)| key != name);
    }
}

/// Pid and start token of the retained, unreaped child; `None` when either is unavailable.
fn capture_process_identity(child: &ChildState) -> Option<crate::proc_info::ProcessIdentity> {
    let native = child.child.as_ref()?.value.as_ref()?;
    let pid = native.process_id()?;
    let start = process_start_for_platform(&**native, pid)?;
    Some(crate::proc_info::ProcessIdentity { pid, start })
}

/// macOS start token, read by pid while the caller holds the unreaped child.
#[cfg(target_os = "macos")]
fn process_start_for_platform(_native: &(dyn Child + Send + Sync), pid: u32) -> Option<u64> {
    crate::proc_info::process_start_token(pid)
}

/// Windows creation time, from the retained child handle; the pid is never reopened.
#[cfg(windows)]
fn process_start_for_platform(native: &(dyn Child + Send + Sync), _pid: u32) -> Option<u64> {
    use windows::Win32::{
        Foundation::{FILETIME, HANDLE},
        System::Threading::GetProcessTimes,
    };
    let raw = native.as_raw_handle()?;
    let mut creation = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let queried =
        // SAFETY: `raw` is the retained child's own process handle, held under its custody lock; all four outputs are writable.
        unsafe { GetProcessTimes(HANDLE(raw), &mut creation, &mut exited, &mut kernel, &mut user) };
    queried.ok()?;
    Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

/// No start token on other platforms, so no identity and no foreground worker.
#[cfg(not(any(target_os = "macos", windows)))]
fn process_start_for_platform(_native: &(dyn Child + Send + Sync), _pid: u32) -> Option<u64> {
    None
}

/// A test's stand-in for reading the app's environment.
#[cfg(all(unix, test))]
type EnvReader = dyn Fn() -> Vec<(std::ffi::OsString, std::ffi::OsString)>;

#[cfg(all(unix, test))]
thread_local! {
    /// A test's action right after a direct launch read its environment snapshot, to change the
    /// environment there as another thread could.
    pub(crate) static AFTER_SNAPSHOT: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
    /// A test's stand-in for reading the app's environment, to give a launch one that differs
    /// from the process's own.
    pub(crate) static READ_ENV: std::cell::RefCell<Option<Box<EnvReader>>> =
        const { std::cell::RefCell::new(None) };
    /// How many raw enumerations of the environment this thread has read, through `CountedEnv`.
    pub(crate) static RAW_ENV_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "pty_spawn_tests.rs"]
mod pty_spawn_tests;
