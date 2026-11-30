use super::*;

fn parse(toml_text: &str) -> Result<RunInNewTab, toml::de::Error> {
    #[derive(serde::Deserialize)]
    struct Wrap {
        run: RunInNewTab,
    }
    toml::from_str::<Wrap>(toml_text).map(|wrap| wrap.run)
}

/// argv is required and kept exactly as written; cwd defaults to the current folder.
#[test]
fn argv_is_kept_as_given_and_cwd_defaults_to_current() {
    let run = parse("run = { argv = [\"/bin/echo\", \"a b\", \"$HOME\"] }").unwrap();
    assert_eq!(run.argv, ["/bin/echo", "a b", "$HOME"]);
    assert_eq!(run.cwd, RunCwd::Current);
    assert_eq!(run.title, None);
}

/// Each cwd form parses; a relative path, an empty argv and an unknown key fail.
#[test]
fn cwd_forms_and_refusals() {
    let home = parse("run = { argv = [\"top\"], cwd = \"home\" }").unwrap();
    assert_eq!(home.cwd, RunCwd::Home);
    let current = parse("run = { argv = [\"top\"], cwd = \"current\" }").unwrap();
    assert_eq!(current.cwd, RunCwd::Current);
    let absolute = if cfg!(windows) { "C:/work" } else { "/work" };
    let path =
        parse(&format!("run = {{ argv = [\"top\"], cwd = \"{absolute}\", title = \"Top\" }}"))
            .unwrap();
    assert_eq!(path.cwd, RunCwd::Path(std::path::PathBuf::from(absolute)));
    assert_eq!(path.title.as_deref(), Some("Top"));
    for bad in [
        "run = { argv = [] }",
        "run = { cwd = \"home\" }",
        "run = { argv = [\"\"] }",
        "run = { argv = [\"top\"], cwd = \"relative/dir\" }",
        "run = { argv = [\"top\"], shell = true }",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

/// The program's file name names the tab and the palette entry when there is no title.
#[test]
fn label_is_the_title_or_the_program_file_name() {
    let named = parse("run = { argv = [\"/usr/bin/top\"], title = \"Watch\" }").unwrap();
    assert_eq!(named.label(), "Watch");
    let bare = parse("run = { argv = [\"/usr/bin/top\", \"-o\"] }").unwrap();
    assert_eq!(bare.label(), "top");
}

/// Every form serializes to the text it parses from, so a saved keymap loads back unchanged.
#[test]
fn every_form_round_trips_through_toml() {
    #[derive(serde::Serialize)]
    struct Wrap<'a> {
        run: &'a RunInNewTab,
    }
    let absolute = if cfg!(windows) { "C:/work" } else { "/work" };
    for cwd in [RunCwd::Current, RunCwd::Home, RunCwd::Path(std::path::PathBuf::from(absolute))] {
        let run = RunInNewTab { argv: vec!["top".into()], cwd, title: Some("Top".into()) };
        let text = toml::to_string(&Wrap { run: &run }).expect("serializes");
        assert_eq!(parse(&text).expect("parses back"), run, "{text}");
    }
}

/// A value built in Rust with no program still has a label rather than panicking.
#[test]
fn label_of_an_empty_argv_is_empty() {
    let run = RunInNewTab { argv: Vec::new(), cwd: RunCwd::Current, title: None };
    assert_eq!(run.label(), "");
}
