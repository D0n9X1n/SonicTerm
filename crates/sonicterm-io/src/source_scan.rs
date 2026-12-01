//! Source scans for tests: the code of a Rust file with its comments and literals blanked.

/// `source` with comments, string literals and char literals blanked to spaces, so only code can
/// name a call; nested block comments and raw strings are skipped whole, and a lifetime is code.
pub(crate) fn code_only(source: &str) -> String {
    scan(source, false)
}

/// `source` with only its comments blanked: literals stay, so a name spelled inside one (such as
/// `env!("CARGO_BIN_EXE_...")`) can be read. Lines match [`code_only`]'s line for line.
pub(crate) fn without_comments(source: &str) -> String {
    scan(source, true)
}

/// Blank `source`'s comments, and its literals too unless `keep_literals`, keeping line breaks.
fn scan(source: &str, keep_literals: bool) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut index = 0;
    let blank = |out: &mut String, from: &[char]| {
        out.extend(from.iter().map(|&chr| if chr == '\n' { '\n' } else { ' ' }));
    };
    while index < chars.len() {
        let rest = &chars[index..];
        let ident_before =
            index > 0 && (chars[index - 1].is_alphanumeric() || chars[index - 1] == '_');
        let end = if rest.starts_with(&['/', '/']) {
            rest.iter().position(|&chr| chr == '\n').unwrap_or(rest.len())
        } else if rest.starts_with(&['/', '*']) {
            let (mut depth, mut at) = (1, 2);
            while at < rest.len() && depth > 0 {
                if rest[at..].starts_with(&['/', '*']) {
                    (depth, at) = (depth + 1, at + 2);
                } else if rest[at..].starts_with(&['*', '/']) {
                    (depth, at) = (depth - 1, at + 2);
                } else {
                    at += 1;
                }
            }
            at
        } else if !ident_before && (rest.starts_with(&['r', '#']) || rest.starts_with(&['r', '"']))
        {
            let hashes = rest[1..].iter().take_while(|&&chr| chr == '#').count();
            let mut closing = vec!['"'];
            closing.extend(std::iter::repeat_n('#', hashes));
            let open = 2 + hashes;
            (open..rest.len())
                .find(|&at| rest[at..].starts_with(&closing))
                .map_or(rest.len(), |at| at + closing.len())
        } else if rest[0] == '"' {
            let mut at = 1;
            while at < rest.len() && rest[at] != '"' {
                at += if rest[at] == '\\' { 2 } else { 1 };
            }
            at + 1
        } else if rest[0] == '\'' && rest.get(1) == Some(&'\\') {
            (3..rest.len()).find(|&at| rest[at] == '\'').map_or(rest.len(), |at| at + 1)
        } else if rest[0] == '\'' && rest.get(2) == Some(&'\'') {
            3
        } else {
            0
        };
        if end == 0 {
            // When: no comment or literal starts here, the character is code.
            out.push(rest[0]);
            index += 1;
        } else {
            let end = end.min(rest.len());
            if keep_literals && rest[0] != '/' {
                // When: literals are kept and this one is a literal, not a comment.
                out.extend(&rest[..end]);
            } else {
                blank(&mut out, &rest[..end]);
            }
            index += end;
        }
    }
    out
}
