//! Test-only: the one way sonicterm-app's tests build a tmux or rmux command.
//!
//! A tmux or rmux started without `-L <name>` or `-S <path>` talks to the default server of
//! the user running it, and a server kill there ends every session they have. So every command
//! built here names its private server first. A caller names the multiplexer by its
//! [`Multiplexer`] kind, never by a program-name string, and the kind maps to its program here.
//!
//! A server value that could be read as something else (empty, flag-looking, or holding
//! whitespace, a NUL or a shell metacharacter) is refused. Both flags are then deny by default:
//! an `-L` name matches `^[A-Za-z0-9_-]+$` and is not `default` in any case (tmux resolves
//! `-L ./default` to the default server's socket); an `-S` path is absolute, has no `..`
//! segment, its last component is not `default` in any case, and, with symbolic links
//! resolved, it is not inside a real socket directory ([`real_socket_directories`]).
//!
//! The caller's arguments are read as tmux reads its argv: option clusters run until the
//! first word that is not one (or `--`), and that word is the command. Before it, only the
//! no-value letters in `OPTION_LETTERS` are accepted, so a cluster holding `L` or `S`
//! (`-uLother` is `-u -L other` to tmux), `-f` or any unknown letter is refused. From the
//! command on, a word equal to or starting with `-L` or `-S` is refused.
//! The only command without a server is the version query, which starts none.
//! Nothing here runs a command.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use sonicterm_types::multiplexer::Multiplexer;

/// The private server a command talks to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Server {
    /// `-L <name>`: a named socket in the multiplexer's socket directory.
    Name(String),
    /// `-S <path>`: a socket at an explicit path.
    Socket(PathBuf),
}

/// Why a command was not built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MultiplexerCommandError {
    /// The server value is empty.
    EmptyServer,
    /// The server value starts with `-`, so it would be read as a flag.
    FlagLikeServer(String),
    /// The server value holds whitespace, a NUL or a shell metacharacter.
    UnsafeServer(String),
    /// The `-L` value is `default` in some case, the default server's name.
    DefaultServer,
    /// The `-L` value holds a character outside `A-Za-z0-9_-`, so it could be a path.
    UnsafeName(String),
    /// The `-S` value is relative, has a `..` segment, or ends in `default`.
    UnsafeSocket(String),
    /// The `-S` value reaches a real server's socket directory, by identity.
    #[cfg_attr(not(unix), allow(dead_code))]
    RealServerSocket(String),
    /// The `-S` value cannot be resolved (a link loop, a denied search, a file used as a
    /// folder, a dangling link), so it is refused rather than accepted.
    #[cfg_attr(not(unix), allow(dead_code))]
    Unresolvable(String),
    /// A caller's argument is a later `-L` or `-S`, which would override the private server.
    LaterServerFlag(String),
    /// An option before the command is not one of tmux's known no-value options.
    UnknownOption(String),
}

/// tmux's global option letters that take no value; every other letter before the command is
/// refused.
const OPTION_LETTERS: &[char] = &['2', 'C', 'D', 'l', 'N', 'u', 'v', 'V'];

/// Shell metacharacters a server value may not hold.
const REFUSED_CHARACTERS: &[char] = &['<', '>', '|', '&', ';', '`', '$', '(', ')', '\0'];

/// tmux's socket name for the default server, refused as a `-L` value in any case.
const DEFAULT_SERVER: &str = "default";

/// The variables that move a multiplexer's socket directory off `/tmp`: tmux reads
/// `TMUX_TMPDIR`, rmux 0.10.0 reads `RMUX_TMPDIR` and `TMUX_TMPDIR`, and some newer builds use
/// `TMPDIR`.
const SOCKET_DIRECTORY_VARIABLES: [&str; 3] = ["TMUX_TMPDIR", "RMUX_TMPDIR", "TMPDIR"];

/// The base of every socket directory when no variable moves it; on macOS a link to
/// `/private/tmp`, which the identity check follows.
const SOCKET_DIRECTORY_FALLBACK: &str = "/tmp";

/// Every directory where a real tmux or rmux server of `uid` keeps its sockets, as tmux builds
/// the path: each non-empty [`SOCKET_DIRECTORY_VARIABLES`] value `variable` returns, then
/// `/tmp`, joined with `<name>-<uid>` for each multiplexer.
pub(crate) fn real_socket_directories(
    variable: impl Fn(&str) -> Option<std::ffi::OsString>,
    uid: u32,
) -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = SOCKET_DIRECTORY_VARIABLES
        .iter()
        .filter_map(|name| variable(name).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .collect();
    bases.push(PathBuf::from(SOCKET_DIRECTORY_FALLBACK));
    bases
        .iter()
        .flat_map(|base| Multiplexer::ALL.map(|kind| base.join(format!("{}-{uid}", kind.name()))))
        .collect()
}

/// The (device, inode) pair of `path`, links followed.
#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

/// Whether `error` says only that a path component does not exist.
#[cfg(unix)]
fn missing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

/// The identity of each of `directories` that exists, links followed. One that does not exist
/// cannot be reached and is skipped; any other error refuses, so nothing fails open.
#[cfg(unix)]
fn protected_identities(
    directories: &[PathBuf],
) -> Result<Vec<(u64, u64)>, MultiplexerCommandError> {
    let mut identities = Vec::new();
    for directory in directories {
        match identity(directory) {
            Ok(found) => identities.push(found),
            Err(error) if missing(&error) || error.raw_os_error() == Some(libc::ENOTDIR) => {}
            Err(error) => {
                return Err(MultiplexerCommandError::Unresolvable(format!(
                    "{}: {error}",
                    directory.display()
                )));
            }
        }
    }
    Ok(identities)
}

/// Refuses the absolute socket `path` when it reaches a protected directory by identity, or when
/// it cannot be resolved. The deepest existing ancestor is resolved strictly: a missing
/// component is accepted only when nothing at all, not even a dangling link, is there, and
/// every other error (a loop, a denied search, a file used as a folder) refuses. Then that
/// resolved ancestor and each of its own ancestors must not be the same file as a protected
/// directory, which covers a case variant on a case-insensitive volume, nesting and links.
#[cfg(unix)]
fn refuse_protected_socket(
    path: &Path,
    identities: &[(u64, u64)],
) -> Result<(), MultiplexerCommandError> {
    let shown = || path.to_string_lossy().into_owned();
    let unresolvable = |error: std::io::Error| {
        MultiplexerCommandError::Unresolvable(format!("{}: {error}", shown()))
    };
    for prefix in path.ancestors() {
        let resolved = match prefix.canonicalize() {
            Ok(resolved) => resolved,
            Err(error) if missing(&error) => continue,
            Err(error) => return Err(unresolvable(error)),
        };
        let remainder = path.strip_prefix(prefix).unwrap_or(Path::new(""));
        if let Some(first) = remainder.components().next() {
            match std::fs::symlink_metadata(resolved.join(first)) {
                Err(error) if missing(&error) => {}
                Err(error) => return Err(unresolvable(error)),
                Ok(_) => {
                    return Err(MultiplexerCommandError::Unresolvable(format!(
                        "{}: {} does not resolve",
                        shown(),
                        first.as_os_str().to_string_lossy()
                    )));
                }
            }
        }
        for ancestor in resolved.ancestors() {
            if identities.contains(&identity(ancestor).map_err(unresolvable)?) {
                return Err(MultiplexerCommandError::RealServerSocket(shown()));
            }
        }
        return Ok(());
    }
    Err(MultiplexerCommandError::Unresolvable(shown()))
}

/// Refuses a socket of one of this user's real servers, with the socket directories read
/// through `variable`.
#[cfg(unix)]
fn refuse_real_server_socket(
    path: &Path,
    variable: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), MultiplexerCommandError> {
    let directories = real_socket_directories(variable, real_uid());
    refuse_protected_socket(path, &protected_identities(&directories)?)
}

/// Without a uid (Windows) no socket directory is built from one, so only the syntax rules apply.
#[cfg(not(unix))]
fn refuse_real_server_socket(
    _path: &Path,
    _variable: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), MultiplexerCommandError> {
    Ok(())
}

/// The current process's real user id, which tmux builds its socket directory from.
#[cfg(unix)]
fn getuid() -> u32 {
    // SAFETY: `getuid` takes no arguments, cannot fail and touches no memory we own.
    unsafe { libc::getuid() }
}

/// The real user id tmux builds its socket directory from.
#[cfg(unix)]
fn real_uid() -> u32 {
    getuid()
}

/// Refuses an `-L` name that is not a plain word or is the default server's name.
fn check_name(text: &str) -> Result<(), MultiplexerCommandError> {
    let plain = |character: char| character.is_ascii_alphanumeric() || "_-".contains(character);
    if !text.chars().all(plain) {
        return Err(MultiplexerCommandError::UnsafeName(text.to_owned()));
    }
    if text.eq_ignore_ascii_case(DEFAULT_SERVER) {
        return Err(MultiplexerCommandError::DefaultServer);
    }
    Ok(())
}

/// Refuses an `-S` path that is relative, has a `..` segment, ends in `default`, or is a
/// socket of a real server, reading the socket directories from this process's environment.
fn check_socket(path: &Path) -> Result<(), MultiplexerCommandError> {
    check_socket_in(path, |name| std::env::var_os(name))
}

/// [`check_socket`] with the socket directories read through `variable`, so a test can pass
/// its own environment instead of setting this process's.
fn check_socket_in(
    path: &Path,
    variable: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), MultiplexerCommandError> {
    let unsafe_socket =
        || MultiplexerCommandError::UnsafeSocket(path.to_string_lossy().into_owned());
    if !path.is_absolute() {
        return Err(unsafe_socket());
    }
    // The raw segments, split on both separators: `Path::components` drops an inner `.`, so
    // `<dir>/default/.` would otherwise read as a socket named `default`.
    let text = path.to_string_lossy();
    let segments: Vec<&str> = text.split(['/', '\\']).filter(|part| !part.is_empty()).collect();
    if segments.iter().any(|part| *part == "." || *part == "..") {
        return Err(unsafe_socket());
    }
    if segments.last().is_none_or(|name| name.eq_ignore_ascii_case(DEFAULT_SERVER)) {
        return Err(unsafe_socket());
    }
    refuse_real_server_socket(path, variable)
}

/// `server` as its flag and value, after refusing a value that could be read as something else.
fn server_arguments(server: &Server) -> Result<(&'static str, &OsStr), MultiplexerCommandError> {
    let (flag, value) = match server {
        Server::Name(name) => ("-L", OsStr::new(name.as_str())),
        Server::Socket(path) => ("-S", path.as_os_str()),
    };
    let text = value.to_string_lossy();
    if text.is_empty() {
        return Err(MultiplexerCommandError::EmptyServer);
    }
    if text.starts_with('-') {
        return Err(MultiplexerCommandError::FlagLikeServer(text.into_owned()));
    }
    let unsafe_character =
        |character: char| character.is_whitespace() || REFUSED_CHARACTERS.contains(&character);
    if text.chars().any(unsafe_character) {
        return Err(MultiplexerCommandError::UnsafeServer(text.into_owned()));
    }
    match server {
        Server::Name(name) => check_name(name)?,
        Server::Socket(path) => check_socket(path)?,
    }
    Ok((flag, value))
}

/// Reads `args` as tmux reads its argv and refuses anything that could name another server:
/// before the command, an option cluster holding `L` or `S` or any letter outside
/// `OPTION_LETTERS`; from the command on, a word equal to or starting with `-L` or `-S`.
fn refuse_server_flags<'a>(
    args: impl Iterator<Item = &'a OsStr>,
) -> Result<(), MultiplexerCommandError> {
    let mut command = false;
    for arg in args {
        let text = arg.to_string_lossy();
        if !command {
            if text == "--" {
                command = true;
                continue;
            }
            if let Some(letters) = text.strip_prefix('-').filter(|letters| !letters.is_empty()) {
                if letters.contains(['L', 'S']) {
                    return Err(MultiplexerCommandError::LaterServerFlag(text.into_owned()));
                }
                if !letters.chars().all(|letter| OPTION_LETTERS.contains(&letter)) {
                    return Err(MultiplexerCommandError::UnknownOption(text.into_owned()));
                }
                continue;
            }
            command = true;
        }
        if text.starts_with("-L") || text.starts_with("-S") {
            return Err(MultiplexerCommandError::LaterServerFlag(text.into_owned()));
        }
    }
    Ok(())
}

/// A command for `kind`'s program with its private `server` as the first two arguments, then
/// `args`, none of which may be a later `-L` or `-S`.
pub(crate) fn multiplexer_command<I, A>(
    kind: Multiplexer,
    server: &Server,
    args: I,
) -> Result<Command, MultiplexerCommandError>
where
    I: IntoIterator<Item = A>,
    A: AsRef<OsStr>,
{
    let (flag, value) = server_arguments(server)?;
    let args: Vec<A> = args.into_iter().collect();
    refuse_server_flags(args.iter().map(AsRef::as_ref))?;
    let mut command = Command::new(kind.name());
    command.arg(flag).arg(value).args(args);
    Ok(command)
}

/// `<program> -V`, `kind`'s version query, which starts no server.
pub(crate) fn multiplexer_version_command(kind: Multiplexer) -> Command {
    let mut command = Command::new(kind.name());
    command.arg("-V");
    command
}

#[cfg(test)]
#[path = "multiplexer_command_tests.rs"]
mod multiplexer_command_tests;
