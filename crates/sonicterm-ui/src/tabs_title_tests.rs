//! Pins the tab-title text helpers on their own: the `#N` prefix split, body replacement, and
//! fitting a title into a width with an ellipsis.

use super::*;

/// `strip_index_prefix` returns the text after `#N` and refuses a title with no digits after
/// `#`; `title_body` drops the prefix and its separator.
#[test]
fn the_index_prefix_is_split_only_when_digits_follow_the_hash() {
    assert_eq!(strip_index_prefix("#12 ~/work"), Some(" ~/work"));
    assert_eq!(strip_index_prefix("#x ~/work"), None);
    assert_eq!(strip_index_prefix("Welcome"), None);
    // Digits run into text are part of a name, not an index.
    assert_eq!(strip_index_prefix("#7ops watch"), None);
    assert_eq!(strip_index_prefix("#3"), Some(""));
    assert_eq!(title_body("#3 ~/work"), "~/work");
    assert_eq!(title_body("Welcome"), "Welcome");
    // A name that only starts with `#` is all body.
    assert_eq!(title_body("#7ops watch"), "#7ops watch");
    assert_eq!(title_body("#ops watch"), "#ops watch");
    // An index starts the text: one after a space is part of a name, as renumbering reads it.
    assert_eq!(strip_index_prefix(" #7 watch"), None);
    assert_eq!(title_body(" #7 watch"), "#7 watch");
}

/// Renumbering, body replacement and the rename editor read the same index from every title.
#[test]
fn every_helper_reads_the_same_index() {
    for title in [
        "#3",
        "#3 ",
        "#12 ~/work",
        "#2 \u{f489} zsh",
        "#7ops watch",
        "#ops watch",
        " #7 watch",
        "#7\twatch",
        "#\u{0663} x",
        "Welcome",
        "",
        "#",
        "#3  spaced  ",
    ] {
        let replaced = title_with_replaced_body(title, "X");
        match strip_index_prefix(title) {
            Some(_) => {
                let index = &title[..title.find(' ').unwrap_or(title.len())];
                assert!(replaced.starts_with(&format!("{index} ")), "{title:?} -> {replaced:?}");
                assert!(replaced.ends_with('X'), "{title:?} -> {replaced:?}");
                assert!(!title_body(title).starts_with(index), "{title:?} body keeps no index");
            }
            None => {
                assert_eq!(replaced, "X", "{title:?}");
                assert_eq!(title_body(title), title.trim(), "{title:?}");
            }
        }
    }
    assert_eq!(title_with_replaced_body("#3", "Monitor"), "#3 Monitor");
    assert_eq!(title_body("#3"), "");
}

/// A body replacement keeps the `#N` index, and a title without one becomes the body.
#[test]
fn a_replaced_body_keeps_the_index() {
    assert_eq!(title_with_replaced_body("#2 ~/work", "renamed"), "#2 renamed");
    assert_eq!(title_with_replaced_body("Welcome", "renamed"), "renamed");
    // A leading `#` with no digits is text, not an index.
    assert_eq!(title_with_replaced_body("#ops watch", "Monitor"), "Monitor");
    assert_eq!(title_with_replaced_body("#x ~/work", "renamed"), "renamed");
    assert_eq!(title_with_replaced_body("#7ops watch", "Monitor"), "Monitor");
    assert_eq!(title_with_replaced_body(" #7 watch", "Monitor"), "Monitor");
}

/// A title within the width plus the rounding tolerance is kept whole; a longer one is cut at a
/// grapheme with the ellipsis width reserved, and nothing fits when even the ellipsis does not.
#[test]
fn a_title_is_kept_whole_or_cut_with_an_ellipsis() {
    let advances = |text: &str| -> Vec<(usize, f32)> {
        text.char_indices().map(|(offset, _)| (offset, 10.0)).collect()
    };
    let whole = fit_title_to_width("abc", &advances("abc"), 5.0, 30.0 - TITLE_FIT_TOLERANCE_PX);
    assert_eq!((whole.text.as_str(), whole.cut), ("abc", false));
    let cut = fit_title_to_width("abcdef", &advances("abcdef"), 5.0, 30.0);
    assert!(cut.cut && cut.text.ends_with('…') && cut.width_px <= 30.0 + TITLE_FIT_TOLERANCE_PX);
    let none = fit_title_to_width("abcdef", &advances("abcdef"), 50.0, 30.0);
    assert_eq!((none.text.as_str(), none.cut), ("", true));
}
