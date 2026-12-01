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

/// An absolute socket path on this host, in the temporary folder and outside every socket
/// directory: rooted at `/` on Unix, with the temporary folder's drive on Windows.
fn private_socket() -> PathBuf {
    std::env::temp_dir().join("sonic-private-sock")
}

/// A command names its private server right after the program, before any other argument.
#[test]
fn the_server_comes_first() {
    let named =
        multiplexer_command(TMUX, &Server::Name("sonic-test".into()), ["ls"]).expect("named");
    assert_eq!(argv(&named), [TMUX.name(), "-L", "sonic-test", "ls"]);
    let path = private_socket();
    let socket = multiplexer_command(RMUX, &Server::Socket(path.clone()), NO_ARGS).expect("socket");
    assert_eq!(argv(&socket), [RMUX.name(), "-S", path.to_str().expect("text")]);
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

/// An `-S` path is absolute on this host, has no `.` or `..` segment, and its last component
/// is not `default`. Every path is built on this host's temporary folder, so it is absolute on
/// Unix and on Windows alike.
#[test]
fn a_socket_is_an_absolute_path_not_named_default() {
    let base = std::env::temp_dir();
    let refused = [
        base.join("sonic-x").join("default"),
        base.join("sonic-x").join("DEFAULT"),
        base.join("sonic-x").join("Default"),
        base.join("sonic-x").join("default").join(""),
        PathBuf::from("default"),
        PathBuf::from("./sock"),
        PathBuf::from("sock"),
        PathBuf::from("tmp").join("sock"),
        base.join("..").join("sock"),
        base.join("sonic-x").join(".."),
    ];
    for path in refused {
        assert!(check_socket_in(&path, |_| None).is_err(), "{path:?}");
    }
    for name in ["sonic-default-x", "sonic-a..b", "sonic-defaults"] {
        let path = base.join(name);
        assert_eq!(check_socket_in(&path, |_| None), Ok(()), "{path:?}");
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

/// The default socket, any other socket, and a socket reached through a linked folder or a
/// socket link are all refused; a private socket beside them is not.
#[cfg(unix)]
#[test]
fn a_socket_of_a_protected_directory_is_refused() {
    let (_folder, base) = private_folder();
    let protected = protected_directory(&base, TMUX);
    std::fs::write(protected.join("default"), "").expect("a socket stand-in");
    std::os::unix::fs::symlink(&protected, base.join("link")).expect("a linked folder");
    std::os::unix::fs::symlink(protected.join("default"), base.join("sock-link"))
        .expect("a socket link");
    for socket in [protected.join("work"), base.join("link").join("sock"), base.join("sock-link")] {
        let refused = check_in(&base, &socket);
        let refused = matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_)));
        assert!(refused, "{socket:?}");
    }
    assert_eq!(check_in(&base, &base.join("private-sock")), Ok(()));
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

/// (a) `/tmp` on macOS is a link to `/private/tmp`: a socket under a protected directory is
/// refused by either spelling of its base, whichever spelling the environment uses; (d) a
/// socket elsewhere in that base is accepted.
#[cfg(unix)]
#[test]
fn a_base_reached_through_a_link_is_the_same_base() {
    let (_folder, real) = private_folder();
    let link = real.join("linked-base");
    std::os::unix::fs::symlink(&real, &link).expect("a linked base");
    let name = protected_directory(&real, TMUX).file_name().expect("a name").to_owned();
    for spelled in [&real, &link] {
        for through in [&real, &link] {
            let socket = through.join(&name).join("work");
            let refused = check_in(spelled, &socket);
            let refused = matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_)));
            assert!(refused, "{spelled:?} {socket:?}");
        }
        assert_eq!(check_in(spelled, &real.join("elsewhere").join("sock")), Ok(()));
    }
}

/// (a) On this host's own `/tmp`, when a real socket directory is there, a socket under it is
/// refused by `/tmp` and by what `/tmp` links to. It only reads, and skips when there is none.
#[cfg(unix)]
#[test]
fn the_tmp_base_on_this_host_is_refused_by_either_spelling() {
    let tmp = Path::new("/tmp");
    let uid = real_uid();
    let present: Vec<String> = Multiplexer::ALL
        .iter()
        .map(|kind| format!("{}-{uid}", kind.name()))
        .filter(|name| tmp.join(name).is_dir())
        .collect();
    if present.is_empty() {
        eprintln!("skipped: no real tmux or rmux socket directory under /tmp on this host");
        return;
    }
    let resolved = tmp.canonicalize().expect("/tmp resolves");
    for name in &present {
        for base in [tmp, resolved.as_path()] {
            let socket = base.join(name).join("work");
            let refused = check_socket_in(&socket, |_| None);
            let refused = matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_)));
            assert!(refused, "{socket:?}");
        }
    }
}

/// (b, c) With `TMPDIR` set, a socket under `$TMPDIR/tmux-<uid>` or `$TMPDIR/rmux-<uid>` is
/// refused, also through a linked `TMPDIR`; (d) a socket elsewhere in it is accepted, and an
/// empty `TMPDIR` adds no base. The environment is passed in, never set on this process.
#[cfg(unix)]
#[test]
fn the_tmpdir_socket_directories_are_refused() {
    let (_folder, real) = private_folder();
    let link = real.join("linked-tmpdir");
    std::os::unix::fs::symlink(&real, &link).expect("a linked folder");
    let names: Vec<_> = Multiplexer::ALL
        .map(|kind| protected_directory(&real, kind).file_name().expect("a name").to_owned())
        .into();
    for tmpdir in [&real, &link] {
        let variable = |name: &str| (name == "TMPDIR").then(|| tmpdir.clone().into_os_string());
        for name in &names {
            let socket = link.join(name).join("work");
            let refused = check_socket_in(&socket, variable);
            let refused = matches!(refused, Err(MultiplexerCommandError::RealServerSocket(_)));
            assert!(refused, "{tmpdir:?} {socket:?}");
        }
        assert_eq!(check_socket_in(&real.join("private-sock"), variable), Ok(()));
    }
    let empty = |name: &str| (name == "TMPDIR").then(OsString::new);
    assert_eq!(check_socket_in(&real.join(&names[0]).join("work"), empty), Ok(()));
}

/// A private folder for one test, with its resolved path; the folder is removed when the guard drops.
#[cfg(unix)]
fn private_folder() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().expect("a private folder");
    let base = folder.path().canonicalize().expect("resolved");
    (folder, base)
}

/// `kind`'s protected socket directory, `<name>-<uid>`, made under `base`.
#[cfg(unix)]
fn protected_directory(base: &Path, kind: Multiplexer) -> PathBuf {
    let directory = base.join(format!("{}-{}", kind.name(), real_uid()));
    std::fs::create_dir(&directory).expect("a protected directory");
    directory
}

/// [`check_socket_in`] with `base` as the only moved socket base, passed in rather than set on
/// this process.
#[cfg(unix)]
fn check_in(base: &Path, path: &Path) -> Result<(), MultiplexerCommandError> {
    check_socket_in(path, |name| (name == "TMUX_TMPDIR").then(|| base.as_os_str().to_owned()))
}

/// Puts a locked folder's mode back when the test ends, pass or fail, so it can be removed.
#[cfg(unix)]
struct Unlock(PathBuf);

#[cfg(unix)]
impl Drop for Unlock {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// On a case-insensitive volume `TMUX-<uid>/work` is the same file as `tmux-<uid>/work`, so it is
/// refused by identity, not spelling.
#[cfg(unix)]
#[test]
fn a_case_variant_of_a_protected_directory_is_refused() {
    let (_folder, base) = private_folder();
    protected_directory(&base, TMUX);
    std::fs::create_dir(base.join("probe")).expect("a probe folder");
    if !base.join("PROBE").exists() {
        eprintln!("skipped: case-sensitive volume, no case variant names the protected directory");
        return;
    }
    let uid = real_uid();
    let name = TMUX.name();
    let capitalised = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
    for variant in [name.to_uppercase(), capitalised] {
        let socket = base.join(format!("{variant}-{uid}")).join("work");
        assert!(check_in(&base, &socket).is_err(), "{socket:?}");
    }
}

/// A path through a link to itself, or through two links to each other, cannot be resolved, so
/// it is refused rather than accepted.
#[cfg(unix)]
#[test]
fn a_link_loop_is_refused() {
    let (_folder, base) = private_folder();
    std::os::unix::fs::symlink(base.join("cycle"), base.join("cycle")).expect("a self link");
    std::os::unix::fs::symlink(base.join("b"), base.join("a")).expect("a link");
    std::os::unix::fs::symlink(base.join("a"), base.join("b")).expect("a link back");
    for socket in [base.join("cycle").join("work"), base.join("a").join("work"), base.join("cycle")]
    {
        assert!(check_in(&base, &socket).is_err(), "{socket:?}");
    }
}

/// A file used as a folder, or a dangling link in the middle of the path, is refused.
#[cfg(unix)]
#[test]
fn an_unresolvable_component_is_refused() {
    let (_folder, base) = private_folder();
    std::fs::write(base.join("file"), "x").expect("a file");
    std::os::unix::fs::symlink(base.join("nowhere"), base.join("dangling"))
        .expect("a dangling link");
    for socket in [base.join("file").join("sock"), base.join("dangling").join("sock")] {
        assert!(check_in(&base, &socket).is_err(), "{socket:?}");
    }
}

/// A socket anywhere below a protected directory, through folders that exist or not, is refused.
#[cfg(unix)]
#[test]
fn a_path_nested_under_a_protected_directory_is_refused() {
    let (_folder, base) = private_folder();
    for kind in Multiplexer::ALL {
        let protected = protected_directory(&base, kind);
        std::fs::create_dir(protected.join("made")).expect("a nested folder");
        for socket in [
            protected.join("nested").join("work"),
            protected.join("a").join("b").join("c"),
            protected.join("made").join("work"),
        ] {
            assert!(check_in(&base, &socket).is_err(), "{socket:?}");
        }
    }
}

/// A linked folder whose target is a protected directory, or below one, is refused.
#[cfg(unix)]
#[test]
fn a_link_into_a_protected_directory_is_refused() {
    let (_folder, base) = private_folder();
    let protected = protected_directory(&base, TMUX);
    std::fs::create_dir(protected.join("inner")).expect("an inner folder");
    std::os::unix::fs::symlink(&protected, base.join("to-protected")).expect("a link");
    std::os::unix::fs::symlink(protected.join("inner"), base.join("to-inner")).expect("a link");
    for socket in [base.join("to-protected").join("work"), base.join("to-inner").join("work")] {
        assert!(check_in(&base, &socket).is_err(), "{socket:?}");
    }
}

/// A path below a folder this process cannot search (mode 000) cannot be resolved, so it is
/// refused. A process that can still read the folder, such as root, skips the test.
#[cfg(unix)]
#[test]
fn an_unreadable_ancestor_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let (_folder, base) = private_folder();
    let locked = base.join("locked");
    std::fs::create_dir_all(locked.join("inner")).expect("a folder to lock");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("locked");
    let _unlock = Unlock(locked.clone());
    if std::fs::read_dir(&locked).is_ok() {
        eprintln!("skipped: this process (root) bypasses the permission denial the test relies on");
        return;
    }
    for socket in [
        locked.join("sock"),
        locked.join("inner").join("sock"),
        locked.join("missing").join("sock"),
    ] {
        assert!(check_in(&base, &socket).is_err(), "{socket:?}");
    }
}

/// `<private>/link -> <protected>/x` names a socket inside the protected directory, whether or
/// not `x` exists yet.
#[cfg(unix)]
#[test]
fn a_socket_link_into_a_protected_directory_is_refused() {
    let (_folder, base) = private_folder();
    let protected = protected_directory(&base, TMUX);
    std::os::unix::fs::symlink(protected.join("x"), base.join("link")).expect("a socket link");
    std::fs::write(protected.join("y"), "").expect("a socket stand-in");
    std::os::unix::fs::symlink(protected.join("y"), base.join("link-y")).expect("a socket link");
    for socket in [base.join("link"), base.join("link-y")] {
        assert!(check_in(&base, &socket).is_err(), "{socket:?}");
    }
}

/// A socket in a private folder, existing or not, beside a protected directory, is accepted.
#[cfg(unix)]
#[test]
fn a_private_path_that_does_not_exist_yet_is_accepted() {
    let (_folder, base) = private_folder();
    protected_directory(&base, TMUX);
    std::fs::create_dir(base.join("made")).expect("a private folder");
    let uid = real_uid();
    for socket in [
        base.join("not-yet").join("sock"),
        base.join("made").join("sock"),
        base.join(format!("{}-{uid}-other", TMUX.name())).join("sock"),
    ] {
        assert_eq!(check_in(&base, &socket), Ok(()), "{socket:?}");
    }
}

/// A drive path is relative on POSIX, so it is refused there.
#[cfg(unix)]
#[test]
fn a_drive_path_is_not_absolute_on_posix() {
    for value in ["C:/x", "C:\\x", "c:/work/socket", "C:x"] {
        assert!(check_socket_in(Path::new(value), |_| None).is_err(), "{value}");
    }
}

/// A path without both a drive and a root is not absolute on Windows.
#[cfg(windows)]
#[test]
fn a_path_without_a_drive_or_root_is_not_absolute_on_windows() {
    for value in ["\\x", "/x", "C:x", "x\\y"] {
        assert!(check_socket_in(Path::new(value), |_| None).is_err(), "{value}");
    }
}

/// `.` and `..` segments are refused wherever they are, so `<dir>/default/.` cannot normalise to
/// a socket named `default`.
#[test]
fn a_dot_segment_is_refused() {
    let base = std::env::temp_dir();
    for socket in [
        base.join("default").join("."),
        base.join(".").join("x"),
        base.join("x").join("."),
        base.join("x").join("..").join("y"),
        base.join(".").join("default"),
    ] {
        assert!(check_socket_in(&socket, |_| None).is_err(), "{socket:?}");
    }
}
