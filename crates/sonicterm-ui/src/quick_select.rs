//! What quick select labels in a line of text, and the labels it gives.
//!
//! URLs and file paths come from the detectors a Ctrl- or Cmd-click uses, so both name the same
//! text. Nothing here reads the file system: a path is labelled for how it looks. Git hashes are
//! runs of hexadecimal digits as Git prints them.

use std::ops::Range;

use sonicterm_cfg::url_scan::{
    find_urls, target_candidates_at_char_col_for_style, DetectedTarget, PathStyle,
};

/// Most matches that get a label: every pair of two letters.
pub(crate) const MAX_LABELS: usize = 26 * 26;

/// Longest token searched for a path, in bytes; the detector accepts no longer target.
const MAX_PATH_TOKEN_BYTES: usize = 4096;

/// One match in a line: its byte span, and the text a label copies, which can be shorter than the
/// span when a path is followed by a line and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuickMatch {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) text: String,
    pub(crate) is_url: bool,
}

/// Every URL, file path and Git hash in `text`, in order and never overlapping.
///
/// Each token between blanks is read once and gives one path or its hashes, so the work grows with
/// the text and output cannot make it slow.
pub(crate) fn find_matches(text: &str, style: PathStyle) -> Vec<QuickMatch> {
    let mut matches = Vec::new();
    let mut urls = find_urls(text).into_iter().peekable();
    let mut token_start = 0;
    for token in text.split_inclusive(char::is_whitespace) {
        let start = token_start;
        token_start += token.len();
        let token = token.trim_end();
        let end = start + token.len();
        let mut holds_url = false;
        while let Some(url) = urls.next_if(|url| url.start < end) {
            holds_url = true;
            matches.push(QuickMatch {
                start: url.start,
                end: url.end,
                text: url.url,
                is_url: true,
            });
        }
        if holds_url {
            // When: `holds_url`, a path or hash in the same token is a piece of that address.
            continue;
        }
        if let Some((span, path)) = path_in(token, style) {
            matches.push(QuickMatch {
                start: start + span.start,
                end: start + span.end,
                text: path,
                is_url: false,
            });
        } else {
            // When: `path_in` finds none, only such a token's hexadecimal runs can be hashes.
            matches.extend(hashes_in(token).map(|span| QuickMatch {
                start: start + span.start,
                end: start + span.end,
                text: token[span].to_owned(),
                is_url: false,
            }));
        }
    }
    matches
}

/// The path the shared detector finds at `token`'s first separator: its span, and the path alone,
/// without a line and column. The shortest reading wins, which leaves out a sentence's punctuation.
fn path_in(token: &str, style: PathStyle) -> Option<(Range<usize>, String)> {
    let is_separator =
        |character| character == '/' || (style == PathStyle::Windows && character == '\\');
    let separator = token.find(is_separator).filter(|_| token.len() <= MAX_PATH_TOKEN_BYTES)?;
    let column = token[..separator].chars().count();
    target_candidates_at_char_col_for_style(token, column, style, false)
        .into_iter()
        .filter_map(|found| {
            let path = match found.target {
                DetectedTarget::PathCandidate(path) => path,
                DetectedTarget::SourceReference(source) => source.path,
                DetectedTarget::Uri(_) | DetectedTarget::BareName(_) => {
                    // When: a target is a `Uri` or `BareName`, it is not the path at the separator.
                    return None;
                }
            };
            // A date or a fraction has the shape of a relative path but names no file.
            path.contains(char::is_alphabetic).then_some((found.start..found.end, path))
        })
        .min_by_key(|(span, _)| span.len())
}

/// The runs of `token` that look like Git hashes: 7 to 40 lowercase hexadecimal digits, or a full
/// SHA-256's 64, with at least one decimal digit so that a word is not one.
///
/// A run joined to other text by `-`, `_`, `#` or a dot is part of something else: a UUID, a name,
/// a color, a decimal or a file. Two dots join the ends of a commit range.
fn hashes_in(token: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let bytes = token.as_bytes();
    let at = |index: Option<usize>| index.and_then(|index| bytes.get(index)).copied();
    let joins = move |near: Option<u8>, far: Option<u8>| match near {
        Some(b'-' | b'_' | b'#') => true,
        Some(b'.') => far.is_some_and(|byte| byte != b'.' && !byte.is_ascii_punctuation()),
        _ => false,
    };
    let mut start = 0;
    token.split(|character: char| !character.is_ascii_alphanumeric()).filter_map(move |run| {
        let span = start..start + run.len();
        // Every separator found here is one character, whose length moves the next run's start.
        let separator = token[span.end..].chars().next().map_or(0, char::len_utf8);
        start = span.end + separator;
        let hexadecimal =
            run.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'));
        let whole = (7..=40).contains(&run.len()) || run.len() == 64;
        let digits = run.bytes().any(|byte| byte.is_ascii_digit());
        let joined = joins(at(span.start.checked_sub(1)), at(span.start.checked_sub(2)))
            || joins(at(Some(span.end)), at(Some(span.end + 1)));
        (whole && hexadecimal && digits && !joined).then_some(span)
    })
}

/// The label of match `index` of `count`, where a smaller index is nearer the cursor.
///
/// Up to 26 matches take one letter each. Past that, as few letters as needed start two-letter
/// labels, so the nearest matches keep one letter and no label is the start of another.
pub(crate) fn label(index: usize, count: usize) -> String {
    let letter = |position: usize| char::from(b'a' + position as u8);
    // Each letter given up as a label starts 26 longer ones.
    let prefixes = count.min(MAX_LABELS).saturating_sub(26).div_ceil(25);
    let singles = 26 - prefixes;
    if index < singles {
        // When: `index` is below `singles`, the match is near enough for one letter.
        return letter(index).to_string();
    }
    let rest = index - singles;
    [letter(singles + rest / 26), letter(rest % 26)].into_iter().collect()
}

#[cfg(test)]
#[path = "quick_select_tests.rs"]
mod quick_select_tests;
