//! Test-only: the one way sonicterm-app's tests build a tmux or rmux command.
//!
//! A tmux or rmux started without `-L <name>` or `-S <path>` talks to the default server of
//! the user running it, and a server kill there ends every session they have. So every command
//! built here names its private server first, and a server value that could be read as
//! something else (empty, flag-looking, or holding whitespace, a NUL or a shell metacharacter)
//! is refused. The only command without a server is the version query, which starts none.
//! Nothing here runs a command.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

use sonicterm_types::multiplexer::program_name;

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
    /// The program is not tmux or rmux.
    NotMultiplexer(String),
    /// The server value is empty.
    EmptyServer,
    /// The server value starts with `-`, so it would be read as a flag.
    FlagLikeServer(String),
    /// The server value holds whitespace, a NUL or a shell metacharacter.
    UnsafeServer(String),
}

/// Shell metacharacters a server value may not hold.
const REFUSED_CHARACTERS: &[char] = &['<', '>', '|', '&', ';', '`', '$', '(', ')', '\0'];

/// `program` checked to be tmux or rmux, by any path, in any case, with or without `.exe`.
fn checked_program(program: &OsStr) -> Result<&OsStr, MultiplexerCommandError> {
    let text = program.to_string_lossy();
    match program_name(&text) {
        Some(_) => Ok(program),
        None => Err(MultiplexerCommandError::NotMultiplexer(text.into_owned())),
    }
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
    Ok((flag, value))
}

/// A command for `program` with its private `server` as the first two arguments; the caller
/// adds the rest.
pub(crate) fn multiplexer_command(
    program: impl AsRef<OsStr>,
    server: &Server,
) -> Result<Command, MultiplexerCommandError> {
    let program = checked_program(program.as_ref())?;
    let (flag, value) = server_arguments(server)?;
    let mut command = Command::new(program);
    command.arg(flag).arg(value);
    Ok(command)
}

/// `program -V`, the version query, which starts no server.
pub(crate) fn multiplexer_version_command(
    program: impl AsRef<OsStr>,
) -> Result<Command, MultiplexerCommandError> {
    let mut command = Command::new(checked_program(program.as_ref())?);
    command.arg("-V");
    Ok(command)
}

#[cfg(test)]
#[path = "multiplexer_command_tests.rs"]
mod multiplexer_command_tests;
