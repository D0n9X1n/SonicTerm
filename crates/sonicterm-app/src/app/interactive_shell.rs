//! Whether a program and its arguments start a shell that waits for the user, read from the names
//! alone. Whatever is not recognized is not one, since closing a pane suppresses its question only
//! for a shell known to be interactive.

use sonicterm_types::{classify_shell, normalize_proc_name, ShellDialect};

/// Shells without a dialect of their own here; their arguments are read as a POSIX shell's.
const OTHER_SHELLS: [&str; 15] = [
    "ash", "csh", "elvish", "ion", "ksh93", "mksh", "nu", "oksh", "osh", "rbash", "tcsh", "wsl",
    "xonsh", "yash", "ysh",
];

/// Whether `program`, a path or a process name, is a shell; `wsl` runs one.
pub(super) fn is_shell(program: &str) -> bool {
    classify_shell(program) != ShellDialect::Unknown
        || OTHER_SHELLS.contains(&normalize_proc_name(program).as_str())
}

/// Whether `program` started with `args` is a shell that waits at a prompt, not one that runs a
/// command or a script and ends.
pub(super) fn starts_interactive(program: &str, args: &[String]) -> bool {
    match classify_shell(program) {
        ShellDialect::PowerShell => powershell_waits(args),
        ShellDialect::Cmd => cmd_waits(args),
        ShellDialect::Unknown if normalize_proc_name(program) == "wsl" => wsl_waits(args),
        dialect => is_shell(program) && posix_waits(args, dialect == ShellDialect::Fish),
    }
}

/// A POSIX-like shell waits unless `-c`, alone or among joined letters, or a script name is given.
fn posix_waits(args: &[String], fish: bool) -> bool {
    let takes_value = |arg: &str| {
        matches!(arg, "--rcfile" | "--init-file" | "-o" | "+o" | "-O")
            || (fish && matches!(arg, "-C" | "--init-command"))
    };
    options_of(args, takes_value).all(|arg| {
        let command = arg.starts_with("--command") || (!arg.starts_with("--") && arg.contains('c'));
        !command && arg.starts_with(['-', '+'])
    })
}

/// The lowercase name of a PowerShell option, empty for any other word.
fn powershell_option(arg: &str) -> String {
    arg.strip_prefix(['-', '/']).unwrap_or_default().to_ascii_lowercase()
}

/// PowerShell waits after `-NoExit`, or when only options about its session are given.
fn powershell_waits(args: &[String]) -> bool {
    let takes_value = |arg: &str| {
        let options = ["executionpolicy", "ep", "ex", "workingdirectory", "wd", "windowstyle", "w"];
        options.contains(&powershell_option(arg).as_str())
    };
    let session = ["nologo", "noprofile", "nop", "login", "l", "interactive", "i", "mta", "sta"];
    // The first other option decides: a command before `-NoExit` takes it as its own argument.
    options_of(args, takes_value)
        .map(powershell_option)
        .find(|option| !session.contains(&option.as_str()))
        .is_none_or(|option| option == "noexit" || option == "noe")
}

/// Command Prompt waits unless `/c` or `/r` comes before `/k`; its switches can be joined.
fn cmd_waits(args: &[String]) -> bool {
    args.iter()
        .flat_map(|arg| arg.split('/'))
        .filter_map(|switch| switch.chars().next())
        .map(|letter| letter.to_ascii_lowercase())
        .find(|letter| matches!(letter, 'k' | 'c' | 'r'))
        .is_none_or(|letter| letter == 'k')
}

/// `wsl` starts the distribution's shell while only options choosing where are given.
fn wsl_waits(args: &[String]) -> bool {
    let takes_value = |arg: &str| {
        let options =
            ["-d", "--distribution", "--distribution-id", "-u", "--user", "--cd", "--shell-type"];
        options.contains(&arg)
    };
    options_of(args, takes_value).all(|arg| matches!(arg, "--system" | "~"))
}

/// `args` without each option that `takes_value` and the word after it.
fn options_of(args: &[String], takes_value: impl Fn(&str) -> bool) -> impl Iterator<Item = &str> {
    let mut is_value = false;
    args.iter().map(String::as_str).filter(move |arg| {
        let skipped = is_value;
        is_value = !skipped && takes_value(arg);
        !skipped && !is_value
    })
}

#[cfg(test)]
#[path = "interactive_shell_tests.rs"]
mod interactive_shell_tests;
