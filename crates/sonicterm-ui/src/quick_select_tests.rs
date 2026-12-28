use super::*;

/// The text of every match in `line`, in order, checking that each span is where it says.
fn texts(line: &str, style: PathStyle) -> Vec<String> {
    let matches = find_matches(line, style);
    for (index, found) in matches.iter().enumerate() {
        assert!(line[found.start..found.end].contains(&found.text), "{found:?} in {line:?}");
        assert!(index == 0 || matches[index - 1].end <= found.start, "{matches:?} overlap");
    }
    matches.into_iter().map(|found| found.text).collect()
}

/// Paths come from the shared detector, so both grammars are read on every host: absolute, home and
/// relative ones, without a sentence's punctuation, a wrapper or an editor's line and column.
#[test]
fn paths_are_found_in_both_grammars() {
    let posix = PathStyle::Posix;
    for (line, expected) in [
        ("  --> src/main.rs:12:5", vec!["src/main.rs"]),
        ("modified:   crates/app/lib.rs", vec!["crates/app/lib.rs"]),
        (
            "see (/etc/hosts), ~/.zshrc and ../notes.txt.",
            vec!["/etc/hosts", "~/.zshrc", "../notes.txt"],
        ),
        ("\u{4f60}\u{597d} ./\u{6587}\u{4ef6}.txt", vec!["./\u{6587}\u{4ef6}.txt"]),
        ("diff --git a/x.rs b/x.rs", vec!["a/x.rs", "b/x.rs"]),
        ("  File \"/usr/lib/x.py\", line 3", vec!["/usr/lib/x.py"]),
    ] {
        assert_eq!(texts(line, posix), expected, "{line}");
    }
    let windows = PathStyle::Windows;
    for (line, expected) in [
        (r"at C:\work\main.rs:7", vec![r"C:\work\main.rs"]),
        (r"src\lib.rs and ..\notes.txt", vec![r"src\lib.rs", r"..\notes.txt"]),
    ] {
        assert_eq!(texts(line, windows), expected, "{line}");
    }
}

/// Text that only looks like a path gives nothing: a lone slash, a number with slashes, a word.
#[test]
fn plain_text_is_not_a_path() {
    for line in ["ls /", "12/28/2026 3/4", "main.rs", "a \\ b", "// comment", ""] {
        assert_eq!(texts(line, PathStyle::Posix), Vec::<String>::new(), "{line:?}");
    }
}

/// Git's abbreviated and full hashes are found as Git prints them, a range as its two ends.
#[test]
fn git_hashes_are_found() {
    let sha1 = "d52bbcbe0a1b2c3d4e5f60718293a4b5c6d7e8f9";
    let sha256 = "a3f99d89".repeat(8);
    for (line, expected) in [
        ("d52bbcbe perf: scroll", vec!["d52bbcbe"]),
        ("[main (root-commit) 1a2b3c4] x", vec!["1a2b3c4"]),
        ("index 3744e9f1..727e07f9 100644", vec!["3744e9f1", "727e07f9"]),
        ("fixed in 66ee93b8.", vec!["66ee93b8"]),
        (sha1, vec![sha1]),
        (sha256.as_str(), vec![sha256.as_str()]),
    ] {
        assert_eq!(texts(line, PathStyle::Posix), expected, "{line}");
    }
}

/// Words, short or odd-length runs, UUIDs, colors, decimals and file names are not hashes.
#[test]
fn text_with_hexadecimal_digits_is_not_a_hash() {
    for line in [
        "defaced effaced",
        "abc123",
        "550e8400-e29b-41d4-a716-446655440000",
        "#1a2b3c4d 0x1234abcd",
        "3.14159265",
        "1234567.log",
        "D52BBCBE",
        &"1a".repeat(21),
        "deadbeef1_x",
    ] {
        assert_eq!(texts(line, PathStyle::Posix), Vec::<String>::new(), "{line}");
    }
}

/// A URL keeps its whole text: no path or hash is taken out of it.
#[test]
fn a_url_is_not_also_a_path_or_a_hash() {
    let line = "https://a.co/x/d52bbcbe and src/a.rs";
    assert_eq!(texts(line, PathStyle::Posix), ["https://a.co/x/d52bbcbe", "src/a.rs"]);
}

/// Work grows with the text, not with its square, for output built to defeat the scan.
#[test]
fn hostile_text_is_scanned_in_bounded_time() {
    let started = std::time::Instant::now();
    for pattern in ["a/", "/ ", "(/a", "1a2b3c4 ", "a/b, ", "\"/x ", "[", "x/y|"] {
        let line = pattern.repeat(60_000 / pattern.len());
        let _ = find_matches(&line, PathStyle::Posix);
        let _ = find_matches(&line, PathStyle::Windows);
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
}

/// Up to 26 matches need one letter. Past that the first ones keep a single letter while any
/// is left, no label starts another, and 676 matches use every pair of letters.
#[test]
fn labels_are_short_first_and_never_prefix_each_other() {
    for count in [1, 26, 27, 51, 52, 100, 651, 652, MAX_LABELS] {
        let labels: Vec<String> = (0..count).map(|index| label(index, count)).collect();
        assert_eq!(labels[0].len(), if count <= 651 { 1 } else { 2 }, "{count}");
        assert!(labels.is_sorted_by_key(String::len), "{count}: the first are the shortest");
        assert!(labels.iter().all(|label| label.len() <= 2));
        let unique: std::collections::BTreeSet<&String> = labels.iter().collect();
        assert_eq!(unique.len(), count);
        for single in labels.iter().filter(|label| label.len() == 1) {
            let starts = labels.iter().filter(|label| label.starts_with(single.as_str())).count();
            assert_eq!(starts, 1, "{count}: {single} also starts a longer label");
        }
    }
    let all_single: String = (0..26).map(|index| label(index, 26)).collect();
    assert_eq!(all_single, "abcdefghijklmnopqrstuvwxyz");
    assert_eq!(
        (label(24, 27), label(25, 27), label(26, 27)),
        ("y".into(), "za".into(), "zb".into())
    );
}
