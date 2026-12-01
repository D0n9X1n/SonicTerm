//! Test-only: the one way sonicterm-app's tests build a tmux or rmux command.
//!
//! A tmux or rmux started without `-L <name>` talks to the default server of the user running
//! it, and a server kill there ends every session they have. So every command built here names
//! its private server first, and only ever as `-L <name>`: there is no socket-path form, so no
//! path a caller gives (a link, a hard link, a mount) can reach another server's socket. A
//! caller names the multiplexer by its [`Multiplexer`] kind, never by a program-name string, and
//! the kind maps to its program here.
//!
//! A name that could be read as something else (empty, flag-looking, or holding whitespace, a
//! NUL or a shell metacharacter) is refused. The name then matches `^[A-Za-z0-9_-]+$` and is not
//! `default` in any case (tmux resolves `-L ./default` to the default server's socket).
//!
//! The caller's arguments are read as tmux reads its argv: option clusters run until the
//! first word that is not one (or `--`), and that word is the command. Before it, only the
//! no-value letters in `OPTION_LETTERS` are accepted, so a cluster holding `L` or `S`
//! (`-uLother` is `-u -L other` to tmux), `-f` or any unknown letter is refused. From the
//! command on, a word equal to or starting with `-L` or `-S` is refused.
//! The only command without a server is the version query, which starts none.
//! Nothing here runs a command.

use std::ffi::OsStr;
use std::process::Command;

use sonicterm_types::multiplexer::Multiplexer;

/// The private server a command talks to: only ever a name, never a socket path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Server {
    /// `-L <name>`: a named socket in the multiplexer's socket directory.
    Name(String),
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

/// `server` as its flag and value, after refusing a value that could be read as something else.
fn server_arguments(server: &Server) -> Result<(&'static str, &OsStr), MultiplexerCommandError> {
    let Server::Name(name) = server;
    let (flag, value) = ("-L", OsStr::new(name.as_str()));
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
    check_name(name)?;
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
