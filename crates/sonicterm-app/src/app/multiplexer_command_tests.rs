use std::ffi::OsString;

use super::*;

/// tmux, by kind.
const TMUX: Multiplexer = Multiplexer::Tmux;
/// rmux, by kind.
const RMUX: Multiplexer = Multiplexer::Rmux;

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
    assert_eq!(argv(&named), [TMUX.name(), "-L", "sonic-test", "ls"]);
    let socket = multiplexer_command(RMUX, &Server::Socket("/private/tmp/sock".into()), NO_ARGS)
        .expect("socket");
    assert_eq!(argv(&socket), [RMUX.name(), "-S", "/private/tmp/sock"]);
}

/// The version query is `program -V` and nothing else.
#[test]
fn the_version_query_names_no_server() {
    for kind in Multiplexer::ALL {
        assert_eq!(argv(&multiplexer_version_command(kind)), [kind.name(), "-V"]);
    }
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

/// `-L default`, in any case, names the default server, so it is refused, and so is a socket
/// path ending in `default`.
#[test]
fn the_default_socket_name_is_refused() {
    for value in ["default", "DEFAULT", "Default"] {
        let refused = multiplexer_command(TMUX, &Server::Name(value.into()), NO_ARGS);
        assert_eq!(refused.err(), Some(MultiplexerCommandError::DefaultServer), "{value}");
    }
    let path = multiplexer_command(TMUX, &Server::Socket("/private/tmp/default".into()), NO_ARGS);
    assert!(matches!(path, Err(MultiplexerCommandError::UnsafeSocket(_))));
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
    assert_eq!(argv(&ordinary), [TMUX.name(), "-L", "x", "split-window", "-l", "3", "-s"]);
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
    assert_eq!(argv(&known), [TMUX.name(), "-L", "qa-one", "-u", "-2N", "list-sessions"]);
    let flags = multiplexer_command(TMUX, &server, ["display", "-p", "-t", "=s:", "-F", "#{x}"])
        .expect("ok");
    assert_eq!(
        argv(&flags),
        [TMUX.name(), "-L", "qa-one", "display", "-p", "-t", "=s:", "-F", "#{x}"]
    );
}

/// An `-L` name is letters, digits, `_` and `-` only and never `default` in any case, so a
/// path such as `./default`, which tmux resolves to the default socket, is refused.
#[test]
fn a_name_is_a_plain_word_and_never_the_default() {
    for value in ["./default", "default/", "Default", "../x", "a/b", "", "a.b", "a\\b", "x:y"] {
        let refused = multiplexer_command(TMUX, &Server::Name(value.into()), NO_ARGS);
        assert!(refused.is_err(), "{value:?}");
    }
    for value in ["sonic-x", "qa_one", "A1", "defaults", "my-default"] {
        assert!(multiplexer_command(TMUX, &Server::Name(value.into()), NO_ARGS).is_ok(), "{value}");
    }
}

/// An `-S` path is absolute, has no `..` segment, and its last component is not `default`.
#[test]
fn a_socket_is_an_absolute_path_not_named_default() {
    for value in [
        "/tmp/tmux-501/default",
        "/private/tmp/DEFAULT",
        "/tmp/x/default/",
        "default",
        "./sock",
        "sock",
        "tmp/sock",
        "/tmp/../tmp/sock",
        "/tmp/x/..",
    ] {
        let refused = multiplexer_command(TMUX, &Server::Socket(value.into()), NO_ARGS);
        assert!(refused.is_err(), "{value:?}");
    }
    for value in ["/private/tmp/sock", "/tmp/default-x", "/tmp/a..b"] {
        assert!(
            multiplexer_command(RMUX, &Server::Socket(value.into()), NO_ARGS).is_ok(),
            "{value}"
        );
    }
}

/// tmux keeps a user's sockets in `$TMUX_TMPDIR` (set and non-empty, else `/tmp`) then
/// `tmux-<uid>`; rmux 0.10.0 also reads `RMUX_TMPDIR`.
#[test]
fn the_real_socket_directories_follow_tmux() {
    let names = Multiplexer::ALL.map(Multiplexer::name);
    let none = real_socket_directories(|_| None, 501);
    let expected: Vec<PathBuf> =
        names.iter().map(|name| format!("/tmp/{name}-501").into()).collect();
    assert_eq!(none, expected);
    let empty = real_socket_directories(|_| Some(OsString::new()), 501);
    assert_eq!(empty, expected);
    let moved =
        real_socket_directories(|name| (name == "TMUX_TMPDIR").then(|| OsString::from("/x")), 7);
    assert_eq!(moved[..2], names.map(|name| PathBuf::from(format!("/x/{name}-7"))));
    assert_eq!(moved.len(), 4, "the moved base and /tmp, each with both names");
}

/// The exact default socket, the same socket through a linked folder and a socket under a
/// moved base are all inside a real socket directory; a private socket elsewhere is not.
#[cfg(unix)]
#[test]
fn a_socket_of_the_real_server_is_refused() {
    let uid = real_uid().expect("a uid on Unix");
    for kind in Multiplexer::ALL {
        let socket = format!("/tmp/{}-{uid}/work", kind.name());
        let refused = multiplexer_command(TMUX, &Server::Socket(socket.into()), NO_ARGS);
        assert!(matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_))), "{kind:?}");
    }
    let folder = tempfile::tempdir().expect("a private folder");
    let base = folder.path().canonicalize().expect("resolved");
    let real = base.join(format!("{}-{uid}", TMUX.name()));
    std::fs::create_dir(&real).expect("a socket directory");
    let link = base.join("link");
    std::os::unix::fs::symlink(&real, &link).expect("a linked folder");
    let directories =
        real_socket_directories(|name| (name == "TMUX_TMPDIR").then(|| base.clone().into()), uid);
    assert!(in_real_socket_directory(&real.join("default"), &directories));
    assert!(in_real_socket_directory(&link.join("sock"), &directories));
    assert!(!in_real_socket_directory(&base.join("private-sock"), &directories));
    let linked_socket = base.join("sock-link");
    std::os::unix::fs::symlink(format!("/tmp/{}-{uid}/default", TMUX.name()), &linked_socket)
        .expect("a linked socket");
    let refused = multiplexer_command(TMUX, &Server::Socket(linked_socket), NO_ARGS);
    assert!(matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_))));
}

/// The bases are `TMUX_TMPDIR`, `RMUX_TMPDIR`, `TMPDIR` (each when non-empty) and `/tmp`, each
/// joined with `tmux-<uid>` and `rmux-<uid>`.
#[test]
fn every_base_is_paired_with_both_names() {
    let variable = |name: &str| match name {
        "TMUX_TMPDIR" => Some(OsString::from("/a")),
        "RMUX_TMPDIR" => Some(OsString::from("/b")),
        "TMPDIR" => Some(OsString::from("/c")),
        _ => None,
    };
    let expected: Vec<PathBuf> = ["/a", "/b", "/c", "/tmp"]
        .iter()
        .flat_map(|base| Multiplexer::ALL.map(|kind| format!("{base}/{}-7", kind.name()).into()))
        .collect();
    assert_eq!(real_socket_directories(variable, 7), expected);
}

/// (a) A socket under `/tmp/<name>-<uid>` is refused, and so is the same socket by the path
/// `/tmp` links to (`/private/tmp` on macOS); (d) a socket elsewhere is accepted.
#[cfg(unix)]
#[test]
fn the_tmp_socket_directories_are_refused_through_links() {
    let uid = real_uid().expect("a uid on Unix");
    let tmp = Path::new("/tmp").canonicalize().expect("/tmp resolves");
    for kind in Multiplexer::ALL {
        for base in [Path::new("/tmp"), tmp.as_path()] {
            let socket = base.join(format!("{}-{uid}", kind.name())).join("work");
            let refused = multiplexer_command(kind, &Server::Socket(socket.clone()), NO_ARGS);
            let refused = matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_)));
            assert!(refused, "{socket:?}");
        }
        let elsewhere = tmp.join(format!("sonic-private-{uid}")).join("sock");
        assert!(multiplexer_command(kind, &Server::Socket(elsewhere), NO_ARGS).is_ok());
    }
}

/// (b, c) With `TMPDIR` set and non-empty, a socket under `$TMPDIR/tmux-<uid>` or
/// `$TMPDIR/rmux-<uid>` is refused, also through a linked `TMPDIR`; (d) a socket elsewhere in
/// `TMPDIR` is not. The environment is passed in, never set on this process.
#[cfg(unix)]
#[test]
fn the_tmpdir_socket_directories_are_refused() {
    let uid = real_uid().expect("a uid on Unix");
    let folder = tempfile::tempdir().expect("a private folder");
    let real = folder.path().canonicalize().expect("resolved");
    let link = real.join("linked-tmpdir");
    std::os::unix::fs::symlink(&real, &link).expect("a linked folder");
    for tmpdir in [real.clone(), link.clone()] {
        let variable = |name: &str| (name == "TMPDIR").then(|| tmpdir.clone().into_os_string());
        for kind in Multiplexer::ALL {
            let socket = link.join(format!("{}-{uid}", kind.name())).join("work");
            let refused = check_socket_in(&socket, variable);
            let refused = matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_)));
            assert!(refused, "{tmpdir:?} {socket:?}");
        }
        assert!(check_socket_in(&real.join("private-sock"), variable).is_ok());
    }
    let empty = |name: &str| (name == "TMPDIR").then(OsString::new);
    let socket = real.join(format!("{}-{uid}", TMUX.name())).join("work");
    assert!(check_socket_in(&socket, empty).is_ok());
}
