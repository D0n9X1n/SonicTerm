use super::*;
use crate::{config::Config, keymap::Keymap, theme::Theme};

/// A private scratch directory, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("sonicterm-file-problem-{}-{id}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Write `text` as `name` in a scratch directory and return the problem `load` reports for it.
fn problem(
    name: &str,
    text: &str,
    load: impl Fn(&Path) -> anyhow::Result<()>,
) -> (FileProblem, String) {
    let dir = Scratch::new();
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    let error = load(&path).expect_err("the file has a mistake");
    (FileProblem::of(&error), format!("{error:#}"))
}

/// Each file kind names itself, the line of the mistake and what is wrong there.
#[test]
fn a_mistake_names_the_file_the_line_and_the_reason() {
    let config = |path: &Path| Config::load_strict(path).map(|_| ());
    for (text, line, reason) in [
        ("[font]\nsize = \"big\"\n", Some(2), "wrong type: string, expected f32"),
        ("theme = \"nord\"\n\n[terminal]\nscrollback = -5\n", Some(4), "expected usize"),
        ("[terminal]\ncursor_shape = \"blok\"\n", Some(2), "unknown value, expected one of"),
        ("[window\ncols = 80\n", Some(1), "unclosed table"),
        ("[status_line]\nfont_scale = 7.0\n", None, "status_line.font_scale must be in 0.3..=1.0"),
        (
            "[status_line.segment.health]\nshow = \"sometimes\"\n",
            None,
            "status_line.segment.health: show must be \"always\" or \"active\"",
        ),
    ] {
        let (found, _) = problem("sonicterm.toml", text, config);
        assert_eq!((found.file.as_deref(), found.line), (Some("sonicterm.toml"), line), "{text}");
        assert!(found.reason.contains(reason), "{text}: {}", found.reason);
    }
    let theme = |path: &Path| Theme::load_strict(path).map(|_| ());
    let (found, _) = problem("mine.toml", "name = \"mine\"\nappearance = \"dim\"\n", theme);
    assert_eq!((found.file.as_deref(), found.line), (Some("mine.toml"), Some(2)));
    let keymap = |path: &Path| Keymap::load_strict(path).map(|_| ());
    let (found, _) = problem("keys.toml", "[[binding]]\nkeys = \"f1\"\naction = \n", keymap);
    assert_eq!((found.file.as_deref(), found.line), (Some("keys.toml"), Some(3)));
}

/// The reason never repeats a value from the file, whatever kind of mistake holds it, and a broken
/// keymap leaves the text of its bindings out of the whole error, which goes to the log.
#[test]
fn a_reason_never_repeats_the_files_text() {
    let config = |path: &Path| Config::load_strict(path).map(|_| ());
    for text in [
        "locale = 3\n[font]\nsize = \"hunter2, expected f32\"\n",
        "[terminal]\ncursor_shape = \"hunter2`, expected `x\"\n",
        "[terminal]\nscrollback = \"hunter2\"\n",
        "shell = \"hunter2\n",
        "[status_line.segment.mem]\nclick = \"hunter2\"\n",
        "[status_line]\nleft = [\"hunter2\"]\n",
    ] {
        let (found, _) = problem("sonicterm.toml", text, config);
        assert!(!found.reason.contains("hunter2"), "{text}: {}", found.reason);
        assert!(!found.reason.is_empty() && !found.reason.contains('\n'), "{text}");
    }
    let keymap = |path: &Path| Keymap::load_strict(path).map(|_| ());
    let text = "[meta]\nname = \"x\"\nversion = \"1\"\n[[binding]]\nkeys = \"f1\"\naction = { send_text = \"hunter2\" ] }\n";
    let (found, whole) = problem("keys.toml", text, keymap);
    assert_eq!(found.line, Some(6));
    assert!(!whole.contains("hunter2"), "{whole}");
}

/// A file that cannot be read says so in fixed words, without its directory.
#[test]
fn an_unreadable_file_names_only_itself() {
    let dir = Scratch::new();
    let error = Theme::load_strict(&dir.path().join("gone.toml")).unwrap_err();
    let found = FileProblem::of(&error);
    assert_eq!(found.file.as_deref(), Some("gone.toml"));
    assert_eq!((found.line, found.reason.as_str()), (None, "the file was not found"));
    let path = dir.path().join("bytes.toml");
    std::fs::write(&path, b"name = \"\xff\"\n").unwrap();
    let error = Theme::load_strict(&path).unwrap_err();
    assert_eq!(FileProblem::of(&error).reason, "the file is not UTF-8 text");
}

/// A binding whose action does not load is left out, and the keymap names the first such line; a
/// clean or missing file has none.
#[test]
fn a_skipped_binding_is_reported_with_its_line() {
    let dir = Scratch::new();
    let path = dir.path().join("keys.toml");
    let meta = "[meta]\nname = \"x\"\nversion = \"1\"\n";
    let good = "[[binding]]\nkeys = \"f1\"\naction = \"new_tab\"\n";
    let bad = "[[binding]]\nkeys = \"f2\"\naction = \"no_such_action\"\n";
    std::fs::write(&path, format!("{meta}{good}{bad}{bad}")).unwrap();
    let (keymap, error) = Keymap::load_reporting(&path).unwrap();
    assert_eq!(keymap.bindings.len(), 1);
    let found = FileProblem::of(&error.expect("the skipped binding is reported"));
    assert_eq!((found.file.as_deref(), found.line), (Some("keys.toml"), Some(9)));
    assert!(found.reason.contains("action"), "{}", found.reason);
    assert!(!found.reason.contains("no_such_action"), "{}", found.reason);
    std::fs::write(&path, format!("{meta}{good}")).unwrap();
    assert!(Keymap::load_reporting(&path).unwrap().1.is_none());
}
