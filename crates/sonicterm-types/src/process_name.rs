//! Stable executable-name keys shared by process probes and configuration.

/// Normalize a process name reported by the OS into a stable exact-match key.
///
/// Both POSIX and Windows paths reduce to their basename. One login-shell `-`
/// prefix and one case-insensitive `.exe` suffix are removed before matching.
pub fn normalize_proc_name(raw: &str) -> String {
    let basename = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let basename = basename.strip_prefix('-').unwrap_or(basename);
    let lowercase = basename.to_ascii_lowercase();
    lowercase.strip_suffix(".exe").unwrap_or(&lowercase).to_string()
}

#[cfg(test)]
#[path = "process_name_tests.rs"]
mod process_name_tests;
