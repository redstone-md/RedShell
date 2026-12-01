//! The update check model: which published release counts as an update,
//! when to ask GitHub again and what to announce. The network call itself
//! lives in the app; everything here is pure and unit-tested.
//!
//! Releases come from the GitHub releases list rather than
//! `/releases/latest`, because every 0.0.x release is flagged as a GitHub
//! pre-release and `latest` skips those. GitHub's flag is therefore ignored:
//! the tag decides. A tag with a semver pre-release part (`v0.1.0-beta.1`)
//! is only offered to builds that are pre-releases themselves.

use std::path::Path;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::settings::UpdateSettings;

/// The newest releases of RedShell, newest first.
pub const RELEASES_URL: &str = "https://api.github.com/repos/redstone-md/RedShell/releases?per_page=20";

/// Minimum time between two background checks.
pub const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;

/// A published release the user can update to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The release page, where the downloads are.
    pub url: String,
}

/// The fields RedShell reads from one entry of the GitHub releases list.
#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
}

/// Parses a release tag such as `v0.0.3` or `0.0.3`.
pub fn parse_tag(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// Whether a build of `current` should be offered `candidate`.
pub fn is_update(candidate: &Version, current: &Version) -> bool {
    candidate > current && (candidate.pre.is_empty() || !current.pre.is_empty())
}

/// The newest release in a GitHub releases list response that `current`
/// can update to. Drafts and tags that aren't versions are skipped.
pub fn newest_update(json: &str, current: &Version) -> anyhow::Result<Option<Release>> {
    let releases: Vec<GithubRelease> = serde_json::from_str(json)?;
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| Some(Release { version: parse_tag(&r.tag_name)?, url: r.html_url }))
        .filter(|r| is_update(&r.version, current))
        .max_by(|a, b| a.version.cmp(&b.version)))
}

/// What the update check remembers between runs (a small JSON file in the
/// data directory).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// Unix time of the last check, successful or not.
    pub last_check: Option<i64>,
    /// The version the user chose to skip.
    pub skipped: Option<String>,
}

impl UpdateState {
    /// Reads the state; a missing or unreadable file means a fresh start.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Whether a background check should run at `now` (unix seconds). A last
    /// check in the future (the clock was set back) or too far off to
    /// subtract (a corrupt file) counts as due.
    pub fn check_due(&self, settings: &UpdateSettings, now: i64) -> bool {
        let recent = |last: i64| now.checked_sub(last).is_some_and(|age| (0..CHECK_INTERVAL_SECS).contains(&age));
        settings.check && !self.last_check.is_some_and(recent)
    }

    /// Whether a background check should announce `release`.
    pub fn should_announce(&self, release: &Release) -> bool {
        self.skipped.as_deref() != Some(release.version.to_string().as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn release(version: &str) -> Release {
        Release { version: v(version), url: String::new() }
    }

    const ON: UpdateSettings = UpdateSettings { check: true };

    #[test]
    fn tags_parse_with_or_without_prefix() {
        assert_eq!(parse_tag("v0.0.3"), Some(v("0.0.3")));
        assert_eq!(parse_tag("0.1.0-beta.2"), Some(v("0.1.0-beta.2")));
        assert_eq!(parse_tag("nightly"), None);
        assert_eq!(parse_tag("v0.1"), None);
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_update(&v("0.0.10"), &v("0.0.9")));
        assert!(is_update(&v("0.1.0"), &v("0.0.42")));
        assert!(!is_update(&v("0.0.2"), &v("0.0.2")));
        assert!(!is_update(&v("0.0.1"), &v("0.0.2")));
    }

    #[test]
    fn pre_releases_are_offered_only_to_pre_release_builds() {
        assert!(!is_update(&v("0.1.0-beta.1"), &v("0.0.2")));
        assert!(is_update(&v("0.1.0-beta.2"), &v("0.1.0-beta.1")));
        // The final release supersedes its own pre-releases.
        assert!(is_update(&v("0.1.0"), &v("0.1.0-beta.2")));
    }

    #[test]
    fn parses_captured_github_response() {
        let json = include_str!("../testdata/github_releases.json");
        let found = newest_update(json, &v("0.0.0")).unwrap().unwrap();
        assert_eq!(found.version, v("0.0.1"));
        assert_eq!(found.url, "https://github.com/redstone-md/RedShell/releases/tag/v0.0.1");
        assert_eq!(newest_update(json, &v("0.0.1")).unwrap(), None);
    }

    #[test]
    fn picks_the_newest_eligible_release() {
        let json = r#"[
            {"tag_name": "v0.0.4", "html_url": "draft", "draft": true},
            {"tag_name": "v0.1.0-rc.1", "html_url": "rc"},
            {"tag_name": "v0.0.10", "html_url": "ten"},
            {"tag_name": "v0.0.9", "html_url": "nine"},
            {"tag_name": "latest", "html_url": "junk"}
        ]"#;
        assert_eq!(newest_update(json, &v("0.0.2")).unwrap().unwrap().url, "ten");
        assert!(newest_update("{\"message\": \"Not Found\"}", &v("0.0.2")).is_err());
    }

    #[test]
    fn checks_once_per_interval() {
        let fresh = UpdateState::default();
        assert!(fresh.check_due(&ON, 1_000));
        let checked = UpdateState { last_check: Some(1_000), ..Default::default() };
        assert!(!checked.check_due(&ON, 1_000 + CHECK_INTERVAL_SECS - 1));
        assert!(checked.check_due(&ON, 1_000 + CHECK_INTERVAL_SECS));
        assert!(checked.check_due(&ON, 999), "a clock set back must not block checks");
        for last in [i64::MIN, i64::MAX] {
            assert!(UpdateState { last_check: Some(last), ..Default::default() }.check_due(&ON, 1_000));
        }
    }

    #[test]
    fn disabled_setting_never_checks() {
        let off = UpdateSettings { check: false };
        assert!(!UpdateState::default().check_due(&off, 1_000));
    }

    #[test]
    fn skipped_version_is_not_announced_again() {
        let state = UpdateState { skipped: Some("0.0.3".into()), ..Default::default() };
        assert!(!state.should_announce(&release("0.0.3")));
        assert!(state.should_announce(&release("0.0.4")));
    }

    #[test]
    fn state_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update.json");
        assert_eq!(UpdateState::load(&path), UpdateState::default());
        let state = UpdateState { last_check: Some(42), skipped: Some("0.0.3".into()) };
        state.save(&path).unwrap();
        assert_eq!(UpdateState::load(&path), state);
    }
}
