//! What each macOS command line starts, without starting it.

use super::*;
use sonicterm_app::launch_cli::{parse_launch_args, UsageRule};
use sonicterm_types::CwdSource;

/// The startup decision for `args`, with a real directory as the process cwd.
fn decide(args: &[&str], cwd: &std::path::Path) -> Result<MacStartup, UsageRule> {
    let mut all = vec!["sonicterm-mac"];
    all.extend_from_slice(args);
    let cli = parse_launch_args(all, CliDialect::MacOs, Some(cwd)).map_err(|error| error.rule)?;
    Ok(startup(cli, Some(cwd.to_path_buf()), Some(PathBuf::from("/"))).expect("a macOS mode"))
}

/// The one terminal launch `args` queues.
fn launched(args: &[&str], cwd: &std::path::Path) -> sonicterm_types::TerminalLaunch {
    match decide(args, cwd) {
        Ok(MacStartup::App(requests)) => match requests.as_slice() {
            [LaunchRequest::Terminal(launch)] => launch.clone(),
            other => panic!("expected one terminal launch, got {other:?}"),
        },
        other => panic!("expected the app to run, got {other:?}"),
    }
}

/// A start from Finder or the Dock, with or without the arguments macOS adds, queues nothing, so
/// the app opens its usual shell.
#[test]
fn an_ordinary_start_queues_nothing() {
    let cwd = std::env::temp_dir();
    let plain = Ok(MacStartup::App(Vec::new()));
    assert_eq!(decide(&[], &cwd), plain);
    assert_eq!(decide(&["-psn_0_774385"], &cwd), plain);
    assert_eq!(decide(&["-ApplePersistenceIgnoreState", "YES"], &cwd), plain);
    assert_eq!(decide(&["-NSDocumentRevisionsDebugMode", "YES"], &cwd), plain);
}

/// The program keeps its exact arguments, including empty ones, SonicTerm's own option names and
/// names macOS would use.
#[test]
fn a_command_keeps_every_argument() {
    let cwd = std::env::temp_dir();
    let own = ["%s\\n", "a b", "", "--runtime-smoke", "--hold", "-psn_0_1", "-NSFoo", "YES"];
    for delimiter in ["-e", "--command", "--"] {
        let mut args = vec!["-ApplePersistenceIgnoreState", "YES", delimiter, "/usr/bin/printf"];
        args.extend(own);
        let launch = launched(&args, &cwd);
        let command = launch.command.expect("a command");
        assert_eq!(command.program, "/usr/bin/printf");
        assert_eq!(command.args, own, "{delimiter}");
        assert!(!launch.hold, "the later --hold belongs to the program");
        assert_eq!((launch.cwd, launch.cwd_source), (Some(cwd.clone()), Some(CwdSource::Process)));
    }
}

/// Title, directory and hold reach the first tab, for a command and for a shell.
#[test]
fn terminal_options_reach_the_first_tab() {
    let cwd = std::env::temp_dir();
    let dir = tempfile::tempdir().expect("a directory");
    let option = format!("--dir={}", dir.path().display());
    let launch = launched(&["--title=Logs", &option, "--hold", "-e", "ls"], &cwd);
    assert_eq!((launch.title.as_deref(), launch.hold), (Some("Logs"), true));
    assert_eq!(
        (launch.cwd, launch.cwd_source),
        (Some(dir.path().to_path_buf()), Some(CwdSource::Dir))
    );
    let shell = launched(&["-T", "Work"], &cwd);
    assert_eq!((shell.title.as_deref(), shell.command, shell.cwd), (Some("Work"), None, None));
}

/// The smoke runs only alone, help exits cleanly, and a broken command line names its rule.
#[test]
fn modes_and_errors_follow_the_shared_grammar() {
    let cwd = std::env::temp_dir();
    assert_eq!(decide(&["--runtime-smoke"], &cwd), Ok(MacStartup::RuntimeSmoke));
    assert_eq!(decide(&["--runtime-smoke", "--unexpected"], &cwd), Err(UsageRule::UnknownOption));
    assert_eq!(decide(&["--runtime-smoke", "--hold"], &cwd), Err(UsageRule::Conflict));
    assert_eq!(decide(&["--help"], &cwd), Ok(MacStartup::Exit(0)));
    assert_eq!(decide(&["script.sh"], &cwd), Err(UsageRule::Positional));
    assert_eq!(decide(&["-e"], &cwd), Err(UsageRule::MissingProgram));
    assert_eq!(decide(&["--dir=/no/such/dir"], &cwd), Err(UsageRule::DirNotDirectory));
}

/// `--open-script` queues a draft of the file, resolved against the process cwd.
#[test]
fn open_script_queues_a_draft() {
    let cwd = std::env::temp_dir();
    let Ok(MacStartup::App(requests)) = decide(&["--open-script", "tool.sh"], &cwd) else {
        panic!("a script opens in the app");
    };
    let [LaunchRequest::Script(request)] = requests.as_slice() else {
        panic!("expected one script draft, got {requests:?}");
    };
    assert_eq!(request.launch_path, cwd.join("tool.sh"));
}
