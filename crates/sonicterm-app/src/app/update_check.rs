use std::time::Duration;

use semver::Version;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    Newer { tag: String, url: String },
    UpToDate,
    Unavailable,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Query GitHub releases and compare the newest stable tag with `current`.
pub fn check_latest_release(current: &str) -> UpdateCheckResult {
    let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(6))).build();
    let agent: ureq::Agent = config.into();
    let response = agent
        .get("https://api.github.com/repos/D0n9X1n/SonicTerm/releases")
        .header("User-Agent", "SonicTerm")
        .header("Accept", "application/vnd.github+json")
        .call();
    let Ok(mut response) = response else {
        // When: `response` is an error, report update status unavailable without blocking startup.
        return UpdateCheckResult::Unavailable;
    };
    let Ok(body) = response.body_mut().read_to_string() else {
        // When: the response body cannot be read, preserve the nonfatal unavailable result.
        return UpdateCheckResult::Unavailable;
    };
    latest_release_from_json(current, &body).unwrap_or(UpdateCheckResult::Unavailable)
}

/// Compare the first stable release in list order with `current`; malformed versions are unavailable.
/// With a valid `current`, an unreadable list or no eligible release yields `None`.
pub fn latest_release_from_json(current: &str, body: &str) -> Option<UpdateCheckResult> {
    let Some(current) = parse_version(current) else {
        // When: `current` is malformed, no release can establish that the install is up to date.
        return Some(UpdateCheckResult::Unavailable);
    };
    let releases: Vec<GithubRelease> = serde_json::from_str(body).ok()?;
    for release in releases.into_iter().filter(|release| !release.draft && !release.prerelease) {
        let Some(candidate) = parse_version(&release.tag_name) else {
            // When: `tag_name` is malformed, a later release cannot stand in for this candidate.
            return Some(UpdateCheckResult::Unavailable);
        };
        if !candidate.pre.is_empty() {
            // When: `candidate` is a prerelease, skip it even if GitHub marked it stable.
            continue;
        }
        return Some(if candidate.cmp_precedence(&current).is_gt() {
            UpdateCheckResult::Newer { tag: release.tag_name, url: release.html_url }
        } else {
            // When: `candidate` has equal or lower precedence, a different build is not an update.
            UpdateCheckResult::UpToDate
        });
    }
    None
}

/// Return whether both versions parse and `candidate` has higher SemVer precedence than `current`.
pub fn version_is_newer(current: &str, candidate: &str) -> bool {
    parse_version(candidate)
        .zip(parse_version(current))
        .is_some_and(|(candidate, current)| candidate.cmp_precedence(&current).is_gt())
}

fn parse_version(raw: &str) -> Option<Version> {
    Version::parse(raw.strip_prefix('v').unwrap_or(raw)).ok()
}
