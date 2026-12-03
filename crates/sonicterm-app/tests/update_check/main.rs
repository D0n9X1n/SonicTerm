#![warn(clippy::min_ident_chars)]

use sonicterm_app::app::update_check::{
    latest_release_from_json, version_is_newer, UpdateCheckResult,
};

const RELEASE_URL: &str = "https://example.invalid/release";

fn classify_tag(installed: &str, tag: &str) -> Option<UpdateCheckResult> {
    let body = serde_json::json!([{"tag_name": tag, "html_url": RELEASE_URL}]);
    latest_release_from_json(installed, &body.to_string())
}

#[test]
fn version_compare_uses_semver_precedence() {
    // The boolean helper also compares prereleases, independently of stable-channel selection.
    assert!(version_is_newer("0.10.2", "v0.10.3"));
    assert!(!version_is_newer("0.10.3", "v0.10.3"));
    assert!(!version_is_newer("0.10.4", "v0.10.3"));
    assert!(version_is_newer("v1.5.4-rc.2", "1.5.4-rc.10"));
    assert!(!version_is_newer("1.5.4-rc.10", "v1.5.4-rc.2"));
    assert!(!version_is_newer("1.5.4+build.1", "v1.5.4+build.2"));
    assert!(!version_is_newer("invalid", "v1.5.4"));
    assert!(!version_is_newer("1.5.3", "v1.5.4.99"));
}

#[test]
fn latest_release_ignores_drafts_and_prereleases() {
    // Skip flagged entries before parsing their tags, and never offer a SemVer prerelease as stable.
    let json = r#"
    [
      {"tag_name":"preview","html_url":"https://example.invalid/draft","draft":true},
      {"tag_name":"v0.12.0","html_url":"https://example.invalid/flagged","prerelease":true},
      {"tag_name":"v0.11.0-beta.1","html_url":"https://example.invalid/beta","prerelease":false},
      {"tag_name":"v0.10.3","html_url":"https://example.invalid/stable"}
    ]
    "#;

    assert_eq!(
        latest_release_from_json("0.10.2", json),
        Some(UpdateCheckResult::Newer {
            tag: "v0.10.3".into(),
            url: "https://example.invalid/stable".into(),
        })
    );
    assert_eq!(classify_tag("0.10.2", "v0.11.0-beta.1"), None);
}

#[test]
fn stable_release_updates_an_older_patch_or_its_own_prerelease() {
    // Both upgrades must keep the original tag and release URL, not a normalized version string.
    for installed in ["1.5.3", "1.5.4-rc.1"] {
        assert_eq!(
            classify_tag(installed, "v1.5.4"),
            Some(UpdateCheckResult::Newer { tag: "v1.5.4".into(), url: RELEASE_URL.into() }),
            "installed {installed}"
        );
    }
}

#[test]
fn equal_or_older_release_is_up_to_date_regardless_of_build_metadata() {
    // A rebuild is not an update, even if its metadata sorts after the installed build's.
    for (installed, tag) in
        [("1.5.4", "v1.5.4"), ("1.5.5", "v1.5.4"), ("1.5.4+build.1", "v1.5.4+build.2")]
    {
        assert_eq!(classify_tag(installed, tag), Some(UpdateCheckResult::UpToDate), "tag {tag}");
    }
}

#[test]
fn malformed_installed_version_is_unavailable() {
    // Neither unparseable text nor a numeric component with a leading zero identifies an install.
    for installed in ["invalid", "1.05.3"] {
        assert_eq!(classify_tag(installed, "v1.5.4"), Some(UpdateCheckResult::Unavailable));
    }
}

#[test]
fn malformed_eligible_tag_is_unavailable_without_falling_back() {
    // A later stable release cannot establish whether the first eligible entry is newer.
    assert_eq!(classify_tag("1.5.3", "invalid"), Some(UpdateCheckResult::Unavailable));
    let body = r#"[
      {"tag_name":"invalid","html_url":"https://example.invalid/unknown"},
      {"tag_name":"v1.5.4","html_url":"https://example.invalid/stable"}
    ]"#;
    assert_eq!(latest_release_from_json("1.5.3", body), Some(UpdateCheckResult::Unavailable));
}

#[test]
fn entire_tag_must_be_valid_before_using_or_skipping_it() {
    // Neither numeric prefixes nor malformed prerelease or build suffixes identify a release.
    for tag in ["v1.5.4.99", "v1.05.4", "v1.5.4-rc.01", "v1.5.4+build..1", "v1.5.4 "] {
        assert_eq!(classify_tag("1.5.3", tag), Some(UpdateCheckResult::Unavailable), "tag {tag:?}");
    }
}
