//! Asynchronous background release check and once-per-day terminal notice.

use crate::commands::Command;
use crate::release::registry::{
    ReleaseSource, commits_match, current_build_commit, current_channel, current_version,
};
use anyhow::{Context, Result};
use chrono::{DateTime, TimeDelta, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use toly_store::{AppConfig, Persistable, StorageFormat, UpdateChannel};

/// Cache filename inside `$XDG_STATE_HOME/toly/`.
const CACHE_FILE_NAME: &str = "update-check.json";

/// Sibling lock filename serializing read-modify-write updates to `update-check.json`.
const CACHE_LOCK_FILE_NAME: &str = "update-check.lock";

/// Minimum hours between background release fetches and between terminal notices.
const CHECK_INTERVAL_HOURS: i64 = 24;

/// Minimum minutes before retrying a background spawn when one was just triggered.
const SPAWN_DEBOUNCE_MINUTES: i64 = 10;

/// Environment variable disabling background release checks and notices.
const NO_UPDATE_CHECK_ENV: &str = "TOLY_NO_UPDATE_CHECK";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct UpdateCheckCache {
    #[serde(default)]
    checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    spawned_at: Option<DateTime<Utc>>,
    #[serde(default)]
    channel: UpdateChannel,
    #[serde(default)]
    latest_tag: String,
    #[serde(default)]
    latest_version: String,
    #[serde(default)]
    latest_commit: Option<String>,
    #[serde(default)]
    last_notified_at: Option<DateTime<Utc>>,
    #[serde(default)]
    last_notified_version: Option<String>,
}

impl Persistable for UpdateCheckCache {
    const FORMAT: StorageFormat = StorageFormat::Json;
    const LOCK_FILE_NAME: &'static str = CACHE_LOCK_FILE_NAME;
}

/// Coordinates background release checks and terminal update notices.
pub struct UpdateNotifier;

impl UpdateNotifier {
    /// Returns `true` if update checks/notices must stay silent for this invocation.
    #[must_use]
    pub fn should_skip(command: Option<&Command>, config: &AppConfig) -> bool {
        if !config.update_check {
            return true;
        }
        if env::var_os(NO_UPDATE_CHECK_ENV).is_some_and(|v| v == "1" || v == "true") {
            return true;
        }
        if env::var_os(crate::integrations::shell::COMPLETION_ENV).is_some() {
            return true;
        }
        matches!(
            command,
            Some(
                Command::Run(_)
                    | Command::Activate(_)
                    | Command::Update(_)
                    | Command::Uninstall(_)
                    // It would write next to the state before the old data is moved there.
                    | Command::Migrate(_)
                    | Command::CheckUpdate
                    | Command::HasAccount { .. }
            )
        )
    }

    /// Spawns a detached `toly __check-update` child when the cache is missing or older than 24h.
    pub fn maybe_spawn_background(state_file: &Path, now: DateTime<Utc>) {
        let Some(cache_path) = cache_path_from_state(state_file) else {
            return;
        };
        let Ok((_, should_spawn)) = UpdateCheckCache::update_file_locked(&cache_path, |cache| {
            let fresh = cache.checked_at.is_some_and(|at| {
                now.signed_duration_since(at) < TimeDelta::hours(CHECK_INTERVAL_HOURS)
            });
            let recently_spawned = cache.spawned_at.is_some_and(|at| {
                now.signed_duration_since(at) < TimeDelta::minutes(SPAWN_DEBOUNCE_MINUTES)
            });
            if fresh || recently_spawned {
                return false;
            }
            cache.spawned_at = Some(now);
            true
        }) else {
            return;
        };
        if !should_spawn {
            return;
        }
        let Ok(exe) = env::current_exe() else {
            return;
        };
        let _ = ProcessCommand::new(exe)
            .arg("__check-update")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    /// Prints a one-line notice to `stderr` if `is_tty`, a newer stable version is cached, and we
    /// have not already notified for that version within 24h.
    pub fn maybe_notify(
        state_file: &Path,
        now: DateTime<Utc>,
        is_tty: bool,
        stderr: &mut dyn Write,
    ) {
        if !is_tty {
            return;
        }
        let Some(cache_path) = cache_path_from_state(state_file) else {
            return;
        };
        if !cache_path.exists() {
            return;
        }
        let Ok(current) = current_version() else {
            return;
        };
        let _ = UpdateCheckCache::update_file_locked(&cache_path, |cache| {
            let notice_key = match cache.channel {
                UpdateChannel::Preview => {
                    let Some(remote_commit) = cache.latest_commit.as_deref() else {
                        return;
                    };
                    let same = current_channel() == UpdateChannel::Preview
                        && current_build_commit()
                            .is_some_and(|cur| commits_match(cur, remote_commit));
                    if same {
                        return;
                    }
                    cache.latest_tag.clone()
                }
                UpdateChannel::Stable => {
                    let Ok(latest) = Version::parse(&cache.latest_version) else {
                        return;
                    };
                    if current_channel() == UpdateChannel::Stable && latest <= current {
                        return;
                    }
                    cache.latest_version.clone()
                }
            };
            let recently_notified = cache.last_notified_version.as_deref()
                == Some(notice_key.as_str())
                && cache.last_notified_at.is_some_and(|at| {
                    now.signed_duration_since(at) < TimeDelta::hours(CHECK_INTERVAL_HOURS)
                });
            if recently_notified {
                return;
            }
            let _ = writeln!(
                stderr,
                "toly {notice_key} available (you have {}). Run: toly update",
                env!("TOLY_DISPLAY_VERSION")
            );
            cache.last_notified_at = Some(now);
            cache.last_notified_version = Some(notice_key);
        });
    }

    /// The newer stable version found by the last background check, if any.
    pub fn cached_newer_version(state_file: &Path) -> Option<Version> {
        let cache = UpdateCheckCache::load_file(&cache_path_from_state(state_file)?).ok()?;
        if cache.channel != UpdateChannel::Stable {
            return None;
        }
        let latest = Version::parse(&cache.latest_version).ok()?;
        (latest > current_version().ok()?).then_some(latest)
    }

    /// Queries `source` for the latest release on `channel` and updates the cache file under lock.
    ///
    /// # Errors
    ///
    /// Returns an error if the source fails or the cache cannot be written.
    pub fn refresh_cache_for(
        source: &dyn ReleaseSource,
        state_file: &Path,
        channel: UpdateChannel,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let cache_path = cache_path_from_state(state_file)
            .context("cannot resolve state directory for update cache")?;
        let release = match channel {
            UpdateChannel::Preview => source.latest_preview()?,
            UpdateChannel::Stable => source.latest(false)?,
        };
        UpdateCheckCache::update_file_locked(&cache_path, |cache| {
            cache.checked_at = Some(now);
            cache.spawned_at = None;
            cache.channel = channel;
            cache.latest_tag = release.display_label();
            cache.latest_version = release
                .tag
                .version()
                .map_or_else(|| release.display_label(), ToString::to_string);
            cache.latest_commit = release.commit_sha();
        })
        .with_context(|| format!("failed to save {}", cache_path.display()))?;
        Ok(())
    }

    /// Queries `source` for the latest stable release and updates the cache file under lock.
    ///
    /// # Errors
    ///
    /// Returns an error if the source fails or the cache cannot be written.
    #[cfg(test)]
    pub fn refresh_cache(
        source: &dyn ReleaseSource,
        state_file: &Path,
        now: DateTime<Utc>,
    ) -> Result<()> {
        Self::refresh_cache_for(source, state_file, UpdateChannel::Stable, now)
    }
}

fn cache_path_from_state(state_file: &Path) -> Option<PathBuf> {
    state_file.parent().map(|dir| dir.join(CACHE_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::registry::Release;
    use tempfile::TempDir;

    struct StaticSource(Release);

    impl ReleaseSource for StaticSource {
        fn fetch_releases(&self) -> Result<Vec<Release>> {
            Ok(vec![self.0.clone()])
        }

        fn download(&self, _url: &str) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn notifies_at_most_once_per_day_for_same_version() {
        let dir = TempDir::new().expect("temp dir");
        let state_file = dir.path().join("state.json");
        let now = Utc::now();
        let newer = Release {
            tag: "v99.0.0".parse().expect("tag"),
            prerelease: false,
            target_commitish: None,
            body: None,
            assets: Vec::new(),
        };

        UpdateNotifier::refresh_cache(&StaticSource(newer), &state_file, now)
            .expect("refresh cache");

        let mut buf = Vec::new();
        UpdateNotifier::maybe_notify(&state_file, now, false, &mut buf);
        assert!(buf.is_empty(), "non-TTY stderr must stay quiet");

        UpdateNotifier::maybe_notify(&state_file, now, true, &mut buf);
        let first = String::from_utf8(buf.clone()).expect("utf8");
        assert!(first.contains("99.0.0"), "{first}");

        buf.clear();
        UpdateNotifier::maybe_notify(&state_file, now + TimeDelta::hours(1), true, &mut buf);
        assert!(
            buf.is_empty(),
            "duplicate notice within 24h must be suppressed"
        );

        UpdateNotifier::maybe_notify(&state_file, now + TimeDelta::hours(25), true, &mut buf);
        assert!(!buf.is_empty(), "notice should repeat after 24h");
    }
}
