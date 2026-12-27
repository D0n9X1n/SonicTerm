//! The macOS command line: the launch options every platform shares, and the release smoke.
//! Finder, the Dock and `open` start the app without options, which opens its usual shell.

use std::path::PathBuf;

use sonicterm_app::launch_cli::{terminal_launch, CliDialect, LaunchCli, TerminalCli};
use sonicterm_app::launch_queue::{LaunchRequest, OpenScriptRequest};

/// What a macOS command line asks the binary to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MacStartup {
    /// Run the app, first queueing these requests; none opens the usual shell.
    App(Vec<LaunchRequest>),
    /// Run the release smoke.
    RuntimeSmoke,
    /// Usage was printed: exit with this status, opening nothing.
    Exit(u8),
}

/// Turn a parsed command line into a startup decision; `Err` is a reason to print.
///
/// A command line without options queues nothing, so an ordinary start keeps its shell and its
/// home directory. A relative `--open-script` path resolves against the process cwd.
fn startup(
    cli: LaunchCli,
    process_cwd: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Result<MacStartup, &'static str> {
    match cli {
        LaunchCli::Terminal(terminal) if terminal == TerminalCli::default() => {
            Ok(MacStartup::App(Vec::new()))
        }
        LaunchCli::Terminal(terminal) => {
            let launch = terminal_launch(terminal, CliDialect::MacOs, process_cwd, home);
            Ok(MacStartup::App(vec![LaunchRequest::Terminal(launch)]))
        }
        LaunchCli::OpenScript(path) => {
            OpenScriptRequest::resolve_with_cwd_lookup(path, || process_cwd)
                .map(|request| MacStartup::App(vec![LaunchRequest::Script(request)]))
                .map_err(|_| "a relative --open-script path needs a current directory")
        }
        LaunchCli::RuntimeSmoke => Ok(MacStartup::RuntimeSmoke),
        LaunchCli::Help => Ok(MacStartup::Exit(0)),
        LaunchCli::RefreshShellAssociations | LaunchCli::TearOut(_) => {
            // A Windows-only mode reached macOS, so the shared parser broke its dialect contract.
            Err("this option exists only on Windows")
        }
    }
}

/// Read this process's command line, printing usage when it asks for help or breaks the grammar.
#[cfg(target_os = "macos")]
pub(crate) fn from_command_line() -> MacStartup {
    use sonicterm_app::launch_cli::{home_dir, parse_launch_args, usage, USAGE_EXIT_CODE};
    let process_cwd = std::env::current_dir().ok();
    let parsed = parse_launch_args(std::env::args_os(), CliDialect::MacOs, process_cwd.as_deref());
    let cli = match parsed {
        Ok(cli) => cli,
        Err(error) => {
            // When: parsed holds an `error`, print usage and log the rule without its value.
            eprintln!("sonicterm-mac: {error}\n\n{}", usage(CliDialect::MacOs));
            let logging = sonicterm_cfg::config::Config::default().logging;
            let _log_guard =
                sonicterm_logging::init_in(&logging, &sonicterm_logging::log_dir()).ok();
            error.log();
            return MacStartup::Exit(USAGE_EXIT_CODE);
        }
    };
    if cli == LaunchCli::Help {
        print!("{}", usage(CliDialect::MacOs));
    }
    startup(cli, process_cwd, home_dir()).unwrap_or_else(|reason| {
        eprintln!("sonicterm-mac: {reason}");
        MacStartup::Exit(USAGE_EXIT_CODE)
    })
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod launch_tests;
