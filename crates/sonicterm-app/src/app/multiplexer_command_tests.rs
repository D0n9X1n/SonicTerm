use std::ffi::OsStr;

use sonicterm_types::multiplexer::{RMUX, TMUX};

use super::*;

/// No arguments after the server.
const NO_ARGS: [&str; 0] = [];

/// The program and every argument of `command`, as text.
fn argv(command: &Command) -> Vec<String> {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|part| part.to_string_lossy().into_owned())
        .collect()
}

/// A command names its private server right after the program, before any other argument.
#[test]
fn the_server_comes_first() {
    let named =
        multiplexer_command(TMUX, &Server::Name("sonic-test".into()), ["ls"]).expect("named");
    assert_eq!(argv(&named), [TMUX, "-L", "sonic-test", "ls"]);
    let socket = multiplexer_command(RMUX, &Server::Socket("/private/tmp/sock".into()), NO_ARGS)
        .expect("socket");
    assert_eq!(argv(&socket), [RMUX, "-S", "/private/tmp/sock"]);
}

/// The version query is `program -V` and nothing else.
#[test]
fn the_version_query_names_no_server() {
    let version = multiplexer_version_command(format!("/usr/bin/{TMUX}")).expect("version");
    assert_eq!(argv(&version), [format!("/usr/bin/{TMUX}"), "-V".to_string()]);
}

/// An empty or flag-looking server value is refused, so `-L -V` can never name the server.
#[test]
fn an_empty_or_flag_looking_server_is_refused() {
    let empty = multiplexer_command(TMUX, &Server::Name(String::new()), NO_ARGS);
    assert_eq!(empty.err(), Some(MultiplexerCommandError::EmptyServer));
    for value in ["-V", "-L", "--"] {
        let refused = multiplexer_command(TMUX, &Server::Name(value.into()), NO_ARGS);
        assert_eq!(refused.err(), Some(MultiplexerCommandError::FlagLikeServer(value.into())));
    }
}

/// A server value holding a redirection, a substitution, whitespace or a NUL is refused.
#[test]
fn a_shell_metacharacter_in_the_server_is_refused() {
    for value in [">log", "a|b", "a;b", "`x`", "$(x)", "a b", "a\nb", "a\0b"] {
        let refused = multiplexer_command(RMUX, &Server::Socket(value.into()), NO_ARGS);
        assert_eq!(
            refused.err(),
            Some(MultiplexerCommandError::UnsafeServer(value.into())),
            "{value:?}"
        );
    }
}

/// Only tmux or rmux, by any path, any case and with or without `.exe`, may be built.
#[test]
fn another_program_is_refused() {
    let wrapped = format!("{TMUX}inator");
    for program in ["sh", "", wrapped.as_str()] {
        let server = Server::Name("x".into());
        assert!(matches!(
            multiplexer_command(program, &server, NO_ARGS),
            Err(MultiplexerCommandError::NotMultiplexer(_))
        ));
        assert!(multiplexer_version_command(OsStr::new(program)).is_err());
    }
    assert!(multiplexer_version_command(format!("C:\\bin\\{}.EXE", RMUX.to_uppercase())).is_ok());
}

/// `-L default`, in any case, names the default server, so it is refused; a socket path
/// ending in `default` is not.
#[test]
fn the_default_socket_name_is_refused() {
    for value in ["default", "DEFAULT", "Default"] {
        let refused = multiplexer_command(TMUX, &Server::Name(value.into()), NO_ARGS);
        assert_eq!(refused.err(), Some(MultiplexerCommandError::DefaultServer), "{value}");
    }
    let path = multiplexer_command(TMUX, &Server::Socket("/private/tmp/default".into()), NO_ARGS);
    assert!(path.is_ok());
}

/// A later `-L` or `-S`, alone, joined to its value or after `--`, would override the private
/// server, so it is refused; a lowercase `-l` or `-s` is an ordinary argument.
#[test]
fn a_later_server_flag_is_refused() {
    let server = Server::Name("x".into());
    for args in
        [&["-S", "/tmp/x", "ls"][..], &["-L", "other"], &["-Sfoo"], &["-Lbar"], &["--", "-S", "x"]]
    {
        let refused = multiplexer_command(TMUX, &server, args);
        assert!(matches!(refused, Err(MultiplexerCommandError::LaterServerFlag(_))), "{args:?}");
    }
    let ordinary =
        multiplexer_command(TMUX, &server, ["split-window", "-l", "3", "-s"]).expect("ok");
    assert_eq!(argv(&ordinary), [TMUX, "-L", "x", "split-window", "-l", "3", "-s"]);
}

/// tmux reads `-uLqa-two` as `-u` plus `-L qa-two` and `-2uS/tmp/x` as `-2 -u -S /tmp/x`, so a
/// cluster holding `L` or `S` before the command is refused, as is a second `-L`.
#[test]
fn a_server_letter_in_an_option_cluster_is_refused() {
    let server = Server::Name("qa-one".into());
    for args in [&["-uLqa-two", "list-sessions"][..], &["-2uS/tmp/x", "ls"], &["-Lx", "-Ly"]] {
        let refused = multiplexer_command(TMUX, &server, args);
        assert!(matches!(refused, Err(MultiplexerCommandError::LaterServerFlag(_))), "{args:?}");
    }
}

/// `-f file`, `-c` and any letter outside the known no-value set are refused before the
/// command.
#[test]
fn a_value_taking_or_unknown_option_is_refused() {
    let server = Server::Name("x".into());
    for args in [&["-f", "file", "ls"][..], &["-ffile"], &["-c", "true"], &["-x", "ls"], &["-uq"]] {
        let refused = multiplexer_command(TMUX, &server, args);
        assert!(matches!(refused, Err(MultiplexerCommandError::UnknownOption(_))), "{args:?}");
    }
}

/// After the command word, a word equal to or starting with `-L` or `-S` is refused.
#[test]
fn a_server_flag_after_the_command_is_refused() {
    let server = Server::Name("x".into());
    for args in [&["ls", "-S", "x"][..], &["ls", "-Lother"], &["--", "ls", "-L", "y"]] {
        let refused = multiplexer_command(TMUX, &server, args);
        assert!(matches!(refused, Err(MultiplexerCommandError::LaterServerFlag(_))), "{args:?}");
    }
}

/// Known no-value options, clustered or not, stay accepted before the command, and command
/// flags such as `-f` and `-t` stay accepted after it.
#[test]
fn known_options_before_the_command_stay_accepted() {
    let server = Server::Name("qa-one".into());
    let known = multiplexer_command(TMUX, &server, ["-u", "-2N", "list-sessions"]).expect("ok");
    assert_eq!(argv(&known), [TMUX, "-L", "qa-one", "-u", "-2N", "list-sessions"]);
    let flags = multiplexer_command(TMUX, &server, ["display", "-p", "-t", "=s:", "-F", "#{x}"])
        .expect("ok");
    assert_eq!(argv(&flags), [TMUX, "-L", "qa-one", "display", "-p", "-t", "=s:", "-F", "#{x}"]);
}
