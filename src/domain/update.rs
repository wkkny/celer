//! Release channels, and deciding whether a published build should replace
//! this one. Pure: the `update` adapter fetches and installs, this decides.
//!
//! Every CI build gets one number from a single counter (`GITHUB_RUN_NUMBER`
//! of the release workflow), shared by both channels, so "newer" is just a
//! bigger build number. Local builds are build 0.

use serde::{Deserialize, Serialize};

/// Which stream of builds to follow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Tagged releases (`v1.2.3`).
    #[default]
    Stable,
    /// Every push to `main`.
    Dev,
}

/// What this binary is. Baked in at compile time from the environment
/// variables `CELER_CHANNEL` (`stable`/`dev`), `CELER_BUILD` (a number) and
/// `CELER_COMMIT` (a git sha), which CI sets; a local `cargo build` has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    pub channel: Channel,
    /// `CARGO_PKG_VERSION`, plus `-dev.<build>` on the dev channel.
    pub version: String,
    /// 0 for local builds.
    pub build: u64,
    /// Short commit sha, or empty for local builds.
    pub commit: String,
}

impl BuildInfo {
    pub fn current() -> Self {
        Self::from_env(
            option_env!("CELER_CHANNEL"),
            option_env!("CELER_BUILD"),
            option_env!("CELER_COMMIT"),
        )
    }

    /// `current()` without the compile-time lookups, for tests.
    pub fn from_env(channel: Option<&str>, build: Option<&str>, commit: Option<&str>) -> Self {
        let channel = match channel {
            Some("dev") => Channel::Dev,
            _ => Channel::Stable,
        };
        let build = build.and_then(|s| s.parse().ok()).unwrap_or(0);
        let commit = commit
            .map(|s| s.chars().take(7).collect::<String>())
            .unwrap_or_default();
        let mut version = env!("CARGO_PKG_VERSION").to_string();
        if channel == Channel::Dev && build > 0 {
            version = format!("{version}-dev.{build}");
        }
        Self {
            channel,
            version,
            build,
            commit,
        }
    }

    /// A build from someone's checkout, not from CI.
    pub fn is_local(&self) -> bool {
        self.build == 0
    }
}

/// `latest.json`, published as an asset of every release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub channel: Channel,
    /// Shown to the user, e.g. `0.1.0` or `0.1.0-dev.42`.
    pub version: String,
    pub build: u64,
    /// Short commit sha.
    pub commit: String,
    /// Download URL of the zipped `Celer.app`.
    pub url: String,
    /// Lowercase hex SHA-256 of that zip.
    pub sha256: String,
}

/// Should `published` replace `current` for someone following `wanted`?
/// - Manifests from another channel never count.
/// - Same channel as the running build: only a bigger build number.
/// - Switching channels: any different build (so dev → stable can go back
///   to an older, stable build).
pub fn is_update(current: &BuildInfo, wanted: Channel, published: &Manifest) -> bool {
    if published.channel != wanted {
        return false;
    }
    if current.channel == wanted {
        published.build > current.build
    } else {
        published.build != current.build
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(channel: Channel, build: u64) -> BuildInfo {
        BuildInfo {
            channel,
            version: "0.1.0".into(),
            build,
            commit: "abcdef0".into(),
        }
    }

    fn manifest(channel: Channel, build: u64) -> Manifest {
        Manifest {
            channel,
            version: "0.1.0".into(),
            build,
            commit: "1234567".into(),
            url: "https://example.com/Celer.zip".into(),
            sha256: "deadbeef".into(),
        }
    }

    #[test]
    fn from_env_dev_with_build() {
        let b = BuildInfo::from_env(Some("dev"), Some("42"), Some("abcdefghij"));
        assert_eq!(b.channel, Channel::Dev);
        assert_eq!(b.build, 42);
        assert_eq!(b.commit, "abcdefg");
        assert_eq!(b.version, format!("{}-dev.42", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn from_env_defaults() {
        let b = BuildInfo::from_env(None, None, None);
        assert_eq!(b.channel, Channel::Stable);
        assert_eq!(b.build, 0);
        assert_eq!(b.commit, "");
        assert_eq!(b.version, env!("CARGO_PKG_VERSION"));
        assert!(b.is_local());
    }

    #[test]
    fn from_env_stable_and_invalid_build() {
        let b = BuildInfo::from_env(Some("stable"), Some("nope"), Some("abc"));
        assert_eq!(b.channel, Channel::Stable);
        assert_eq!(b.build, 0);
        assert_eq!(b.commit, "abc");
        assert_eq!(b.version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn from_env_dev_build_zero_keeps_plain_version() {
        let b = BuildInfo::from_env(Some("dev"), Some("0"), None);
        assert_eq!(b.channel, Channel::Dev);
        assert_eq!(b.version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn same_channel_newer_older_equal() {
        let current = info(Channel::Stable, 10);
        assert!(is_update(&current, Channel::Stable, &manifest(Channel::Stable, 11)));
        assert!(!is_update(&current, Channel::Stable, &manifest(Channel::Stable, 10)));
        assert!(!is_update(&current, Channel::Stable, &manifest(Channel::Stable, 9)));
    }

    #[test]
    fn other_channel_manifest_ignored() {
        let current = info(Channel::Stable, 10);
        assert!(!is_update(
            &current,
            Channel::Stable,
            &manifest(Channel::Dev, 99)
        ));
        assert!(!is_update(
            &current,
            Channel::Dev,
            &manifest(Channel::Stable, 99)
        ));
    }

    #[test]
    fn switching_dev_to_stable_older_build_counts() {
        let current = info(Channel::Dev, 50);
        assert!(is_update(
            &current,
            Channel::Stable,
            &manifest(Channel::Stable, 12)
        ));
        // Same build number while switching does not count.
        assert!(!is_update(
            &current,
            Channel::Stable,
            &manifest(Channel::Stable, 50)
        ));
    }

    #[test]
    fn local_build_sees_any_ci_build_as_newer() {
        let current = info(Channel::Stable, 0);
        assert!(is_update(&current, Channel::Stable, &manifest(Channel::Stable, 1)));
        assert!(is_update(&current, Channel::Dev, &manifest(Channel::Dev, 99)));
    }

    #[test]
    fn manifest_json_round_trip_channels() {
        for (channel, label) in [(Channel::Stable, "stable"), (Channel::Dev, "dev")] {
            let m = Manifest {
                channel,
                version: "0.1.0-dev.7".into(),
                build: 7,
                commit: "abcdef0".into(),
                url: "https://example.com/a.zip".into(),
                sha256: "ab".into(),
            };
            let json = serde_json::to_string(&m).unwrap();
            assert!(json.contains(&format!("\"channel\":\"{label}\"")));
            let back: Manifest = serde_json::from_str(&json).unwrap();
            assert_eq!(back, m);

            let from_label: Manifest = serde_json::from_str(&format!(
                r#"{{"channel":"{label}","version":"1","build":1,"commit":"c","url":"u","sha256":"s"}}"#
            ))
            .unwrap();
            assert_eq!(from_label.channel, channel);
        }
    }
}
