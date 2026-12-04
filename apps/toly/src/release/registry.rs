//! GitHub release fetching, SHA-256 verification, and atomic binary replacement.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, SecondsFormat};
use flate2::read::GzDecoder;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::Read;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;
use std::{env, fs};
use tar::Archive;
use toly_store::UpdateChannel;
use ureq::http::{HeaderMap, StatusCode};

/// GitHub repository slug (`owner/repo`).
const GITHUB_REPO: &str = "Lucas-BRT/toly";

/// Optional token for GitHub release metadata requests.
const GITHUB_TOKEN_ENV: &str = "TOLY_GITHUB_TOKEN";

/// Binary filename inside release archives.
pub const BIN_NAME: &str = "toly";

/// Rolling pre-release tag published automatically from `develop`.
pub const PREVIEW_TAG: &str = "preview";

/// Line prefix inside the preview release body declaring the exact built commit SHA.
const PREVIEW_COMMIT_MARKER: &str = "commit:";

/// Number of hex characters shown for short commit labels.
const SHORT_COMMIT_LEN: usize = 7;

/// Minimum hex characters required to treat a string as a commit SHA.
const MIN_COMMIT_HEX_LEN: usize = 7;

/// Checksum manifest filename uploaded with every release (fallback).
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS";

/// Per-asset checksum filename produced by `tools/package-release.sh`.
#[must_use]
pub fn asset_checksum_name(asset_name: &str) -> String {
    format!("{asset_name}.sha256")
}

/// HTTP request timeout for release metadata and asset downloads.
const HTTP_TIMEOUT_SECS: u64 = 10;

/// Maximum bytes accepted from the GitHub Releases JSON metadata endpoint (4 MiB).
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;

/// What may precede the version in a tag.
const VERSION_PREFIX: char = 'v';

/// Maximum bytes accepted when downloading or extracting a release binary archive (128 MiB).
const MAX_RELEASE_BYTES: u64 = 128 * 1024 * 1024;

/// Metadata for a single release asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    /// Asset filename (e.g. `toly-x86_64-unknown-linux-gnu.tar.gz`).
    pub name: String,
    /// Direct download URL.
    pub download_url: String,
}

/// The tag of a release: either a `SemVer` version (with or without leading `v`) or the rolling
/// `preview` tag built from `develop`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReleaseTag {
    Version { text: String, version: Version },
    Preview,
}

impl ReleaseTag {
    /// The `SemVer` version named by this tag, or `None` for rolling tags like `preview`.
    pub(crate) fn version(&self) -> Option<&Version> {
        match self {
            Self::Version { version, .. } => Some(version),
            Self::Preview => None,
        }
    }

    /// True when this tag is the rolling `preview` release.
    pub(crate) const fn is_preview(&self) -> bool {
        matches!(self, Self::Preview)
    }

    /// Whether `asked`, with or without a leading `v`, names this release.
    pub(crate) fn is_named(&self, asked: &str) -> bool {
        match self {
            Self::Preview => matches!(
                asked.trim().to_ascii_lowercase().as_str(),
                "preview" | "dev"
            ),
            Self::Version { text, .. } => without_prefix(asked) == without_prefix(text),
        }
    }
}

/// `tag` without the `v` that may precede its version.
fn without_prefix(tag: &str) -> &str {
    tag.strip_prefix(VERSION_PREFIX).unwrap_or(tag)
}

impl FromStr for ReleaseTag {
    type Err = semver::Error;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.trim().eq_ignore_ascii_case(PREVIEW_TAG) {
            return Ok(Self::Preview);
        }
        Ok(Self::Version {
            version: Version::parse(without_prefix(raw))?,
            text: raw.to_owned(),
        })
    }
}

impl fmt::Display for ReleaseTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Preview => f.pad(PREVIEW_TAG),
            Self::Version { text, .. } => f.pad(text),
        }
    }
}

/// A parsed release entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Git tag (e.g. `v0.7.0` or `preview`).
    pub(crate) tag: ReleaseTag,
    /// Whether GitHub marked this release as a pre-release.
    pub prerelease: bool,
    /// Optional git branch or commit SHA reported by GitHub for this release.
    pub target_commitish: Option<String>,
    /// Optional release notes body (used to read the exact `commit: <sha>` for preview builds).
    pub body: Option<String>,
    /// Attached release assets.
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    /// Returns the lowercase git commit SHA published with this release, if present.
    #[must_use]
    pub fn commit_sha(&self) -> Option<String> {
        if let Some(body) = &self.body {
            for line in body.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed
                    .strip_prefix(PREVIEW_COMMIT_MARKER)
                    .or_else(|| trimmed.strip_prefix("Commit:"))
                {
                    let candidate = rest.trim().trim_matches('`').to_ascii_lowercase();
                    if is_hex_sha(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
        self.target_commitish
            .as_deref()
            .map(|raw| raw.trim().to_ascii_lowercase())
            .filter(|sha| is_hex_sha(sha))
    }

    /// Short 7-character commit label when [`Self::commit_sha`] is available.
    #[must_use]
    pub fn short_commit(&self) -> Option<String> {
        self.commit_sha()
            .map(|sha| sha.chars().take(SHORT_COMMIT_LEN).collect())
    }

    /// Human-readable label shown in CLI notices (e.g. `v0.7.0` or `preview (4a7f610)`).
    #[must_use]
    pub fn display_label(&self) -> String {
        if self.tag.is_preview()
            && let Some(short) = self.short_commit()
        {
            return format!("{PREVIEW_TAG} ({short})");
        }
        self.tag.to_string()
    }
}

fn is_hex_sha(raw: &str) -> bool {
    raw.len() >= MIN_COMMIT_HEX_LEN && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Abstraction over release registries so update logic is testable offline.
#[cfg_attr(test, mockall::automock)]
pub trait ReleaseSource {
    /// Lists releases sorted or unsorted; callers pick by semver or rolling tag.
    ///
    /// # Errors
    ///
    /// Returns an error if the registry cannot be reached or returns invalid JSON.
    fn fetch_releases(&self) -> Result<Vec<Release>>;

    /// Downloads raw bytes from `url`.
    ///
    /// # Errors
    ///
    /// Returns an error on network failure or non-success HTTP status.
    fn download(&self, url: &str) -> Result<Vec<u8>>;

    /// Returns the highest `SemVer` release, excluding rolling tags like `preview` and
    /// filtering out pre-releases unless `include_pre` is set.
    ///
    /// # Errors
    ///
    /// Returns an error if no matching release is available.
    fn latest(&self, include_pre: bool) -> Result<Release> {
        self.fetch_releases()?
            .into_iter()
            .filter(|rel| {
                rel.tag
                    .version()
                    .is_some_and(|v| include_pre || (!rel.prerelease && v.pre.is_empty()))
            })
            .max_by(|a, b| a.tag.version().cmp(&b.tag.version()))
            .context("no matching release found")
    }

    /// Returns the rolling `preview` pre-release built from `develop`.
    ///
    /// # Errors
    ///
    /// Returns an error if no `preview` release has been published yet.
    fn latest_preview(&self) -> Result<Release> {
        self.fetch_releases()?
            .into_iter()
            .find(|rel| rel.tag.is_preview())
            .context("no preview release found")
    }

    /// Finds a release matching `tag` (with or without leading `v`, or `preview`).
    ///
    /// # Errors
    ///
    /// Returns an error if no release matches `tag`.
    fn by_tag(&self, tag: &str) -> Result<Release> {
        self.fetch_releases()?
            .into_iter()
            .find(|rel| rel.tag.is_named(tag))
            .with_context(|| format!("release '{tag}' not found"))
    }
}

/// GitHub Releases API client backed by `ureq`.
pub struct GitHubReleases {
    agent: ureq::Agent,
}

impl GitHubReleases {
    /// Creates a new GitHub Releases client with a bounded timeout.
    #[must_use]
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(HTTP_TIMEOUT_SECS)))
            .build();
        Self {
            agent: config.into(),
        }
    }

    fn check_metadata_status(
        status: StatusCode,
        headers: &HeaderMap,
        authenticated: bool,
    ) -> Result<()> {
        if status.is_success() {
            return Ok(());
        }

        let quota_exhausted = headers
            .get("x-ratelimit-remaining")
            .is_some_and(|remaining| remaining == "0");
        let retry_after = headers
            .get("retry-after")
            .and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
        if status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN && (quota_exhausted || retry_after.is_some()))
        {
            let reset = headers
                .get("x-ratelimit-reset")
                .and_then(|value| value.to_str().ok()?.parse::<i64>().ok())
                .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0));
            let retry = if let Some(seconds) = retry_after {
                format!("retry in {seconds} seconds")
            } else if let Some(reset) = reset.filter(|_| quota_exhausted) {
                format!(
                    "retry after {}",
                    reset.to_rfc3339_opts(SecondsFormat::Secs, true)
                )
            } else {
                "retry later".to_owned()
            };
            if authenticated {
                bail!("GitHub API rate limit exceeded (HTTP {status}). Please {retry}.");
            }
            bail!(
                "GitHub API rate limit exceeded (HTTP {status}). Please {retry} or set {GITHUB_TOKEN_ENV}."
            );
        }

        bail!("HTTP {status}");
    }
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    #[serde(default)]
    target_commitish: Option<String>,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<GhAsset>,
}

impl ReleaseSource for GitHubReleases {
    fn fetch_releases(&self) -> Result<Vec<Release>> {
        let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases?per_page=20");
        let user_agent = format!("{BIN_NAME}/{}", env!("CARGO_PKG_VERSION"));
        let token = env::var(GITHUB_TOKEN_ENV).ok();
        let token = token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty());
        let mut request = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", &user_agent)
            .config()
            .http_status_as_error(false)
            .build();
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut resp = request.call().context("failed to query GitHub releases")?;
        Self::check_metadata_status(resp.status(), resp.headers(), token.is_some())
            .context("failed to query GitHub releases")?;
        let mut raw_bytes = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(MAX_METADATA_BYTES + 1)
            .read_to_end(&mut raw_bytes)
            .context("failed to read GitHub releases body")?;
        if raw_bytes.len() as u64 > MAX_METADATA_BYTES {
            bail!("GitHub releases metadata exceeded size limit");
        }
        let raw: Vec<GhRelease> =
            serde_json::from_slice(&raw_bytes).context("failed to parse GitHub releases JSON")?;
        let mut parsed = Vec::new();
        for item in raw {
            if item.draft {
                continue;
            }
            let Ok(tag) = item.tag_name.parse() else {
                continue;
            };
            parsed.push(Release {
                tag,
                prerelease: item.prerelease,
                target_commitish: item.target_commitish,
                body: item.body,
                assets: item
                    .assets
                    .into_iter()
                    .map(|asset| ReleaseAsset {
                        name: asset.name,
                        download_url: asset.browser_download_url,
                    })
                    .collect(),
            });
        }
        Ok(parsed)
    }

    fn download(&self, url: &str) -> Result<Vec<u8>> {
        let user_agent = format!("{BIN_NAME}/{}", env!("CARGO_PKG_VERSION"));
        let mut resp = self
            .agent
            .get(url)
            .header("User-Agent", &user_agent)
            .call()
            .with_context(|| format!("failed to download {url}"))?;
        let mut bytes = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(MAX_RELEASE_BYTES + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("failed to read body from {url}"))?;
        if bytes.len() as u64 > MAX_RELEASE_BYTES {
            bail!("download from {url} exceeded size limit");
        }
        Ok(bytes)
    }
}

/// Returns the target triple matching this build.
///
/// # Errors
///
/// Returns an error on unsupported OS or CPU architectures.
pub fn current_target() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        (os, arch) => bail!("unsupported platform: {os}/{arch}"),
    }
}

/// Expected release archive filename for `target`.
#[must_use]
pub fn archive_name(target: &str) -> String {
    format!("{BIN_NAME}-{target}.tar.gz")
}

/// Parses the currently compiled crate version as semver.
///
/// # Errors
///
/// Returns an error if `CARGO_PKG_VERSION` is not valid semver.
pub fn current_version() -> Result<Version> {
    Version::parse(env!("CARGO_PKG_VERSION")).context("invalid compiled package version")
}

/// Release channel compiled into this binary (`stable` or `preview`).
#[must_use]
pub fn current_channel() -> UpdateChannel {
    if env!("TOLY_RELEASE_CHANNEL") == "preview" {
        UpdateChannel::Preview
    } else {
        UpdateChannel::Stable
    }
}

/// Git commit SHA compiled into this binary, if available.
#[must_use]
pub fn current_build_commit() -> Option<&'static str> {
    let raw = env!("TOLY_BUILD_COMMIT").trim();
    (!raw.is_empty()).then_some(raw)
}

/// Returns `true` when two commit SHAs refer to the same commit (prefix match of `>= 7` hex chars).
#[must_use]
pub fn commits_match(a: &str, b: &str) -> bool {
    let left = a.trim().to_ascii_lowercase();
    let right = b.trim().to_ascii_lowercase();
    let cmp_len = left.len().min(right.len());
    cmp_len >= MIN_COMMIT_HEX_LEN && left[..cmp_len] == right[..cmp_len]
}

/// Returns `true` when `exe` lives inside Cargo's bin directory (`$CARGO_HOME/bin` or `~/.cargo/bin`).
#[must_use]
pub fn is_cargo_install(exe: &Path) -> bool {
    if let Some(cargo_home) = env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        let cargo_bin = std::path::PathBuf::from(cargo_home).join("bin");
        if exe.starts_with(&cargo_bin) {
            return true;
        }
    }
    exe.to_string_lossy().contains("/.cargo/bin/")
}

/// Verifies `bytes` against the SHA-256 entry for `filename` inside `sums_txt`.
///
/// # Errors
///
/// Returns an error if `filename` is missing from `sums_txt` or the digest mismatches.
pub fn verify_sha256(bytes: &[u8], sums_txt: &str, filename: &str) -> Result<()> {
    let expected = sums_txt
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.next()?.trim_start_matches('*');
            (name == filename).then(|| hash.to_ascii_lowercase())
        })
        .with_context(|| {
            format!("checksum for '{filename}' not found in {CHECKSUMS_ASSET_NAME}")
        })?;

    let digest = Sha256::digest(bytes);
    let actual = digest.iter().fold(String::with_capacity(64), |mut acc, b| {
        use std::fmt::Write as _;
        let _ = write!(acc, "{b:02x}");
        acc
    });
    if actual != expected {
        bail!("checksum mismatch for '{filename}': expected {expected}, got {actual}");
    }
    Ok(())
}

/// Extracts `bin_name` from a `.tar.gz` archive held in memory.
///
/// # Errors
///
/// Returns an error if the archive is corrupt or does not contain `bin_name`.
pub fn extract_binary(archive_bytes: &[u8], bin_name: &str) -> Result<Vec<u8>> {
    let gz = GzDecoder::new(archive_bytes);
    let mut archive = Archive::new(gz);
    for entry in archive.entries().context("failed to read tar entries")? {
        let entry = entry.context("corrupt tar entry")?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let matches_name = entry
            .path()
            .context("invalid tar entry path")?
            .file_name()
            .and_then(|n| n.to_str())
            == Some(bin_name);
        if matches_name {
            let mut buf = Vec::new();
            entry
                .take(MAX_RELEASE_BYTES + 1)
                .read_to_end(&mut buf)
                .context("failed to extract binary from archive")?;
            if buf.len() as u64 > MAX_RELEASE_BYTES {
                bail!("extracted binary '{bin_name}' exceeded maximum allowed size");
            }
            return Ok(buf);
        }
    }
    bail!("binary '{bin_name}' not found inside archive")
}

/// Atomically replaces `target` by writing a unique sibling temp file, syncing it, and renaming.
///
/// # Errors
///
/// Returns an error if the directory is not writable or permissions/rename fail.
pub fn replace_binary_atomically(target: &Path, new_bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let parent = target
        .parent()
        .with_context(|| format!("cannot determine parent directory of {}", target.display()))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(".{BIN_NAME}.update."))
        .tempfile_in(parent)
        .with_context(|| format!("failed to create temporary binary in {}", parent.display()))?;
    tmp.write_all(new_bytes)
        .context("failed to write temporary binary")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))
            .context("failed to set executable mode on temporary binary")?;
    }
    tmp.as_file()
        .sync_all()
        .context("failed to sync temporary binary")?;
    tmp.persist(target)
        .map_err(|err| err.error)
        .with_context(|| format!("failed to replace {}", target.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    struct FakeSource(Vec<Release>);

    impl ReleaseSource for FakeSource {
        fn fetch_releases(&self) -> Result<Vec<Release>> {
            Ok(self.0.clone())
        }
        fn download(&self, _url: &str) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
    }

    fn rel(tag: &str, prerelease: bool) -> Release {
        Release {
            tag: tag.parse().expect("tag"),
            prerelease,
            target_commitish: None,
            body: None,
            assets: Vec::new(),
        }
    }

    #[test]
    fn github_rate_limit_reports_retry_and_authentication_options() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", "0".parse().expect("remaining"));
        headers.insert("x-ratelimit-reset", "1795796424".parse().expect("reset"));
        let error = GitHubReleases::check_metadata_status(StatusCode::FORBIDDEN, &headers, false)
            .expect_err("unauthenticated primary rate limit")
            .to_string();
        assert!(error.contains("retry after 2026-11-27T16:20:24Z"));
        assert!(error.contains(GITHUB_TOKEN_ENV));

        headers.clear();
        headers.insert("retry-after", "60".parse().expect("retry after"));
        let error =
            GitHubReleases::check_metadata_status(StatusCode::TOO_MANY_REQUESTS, &headers, true)
                .expect_err("authenticated secondary rate limit")
                .to_string();
        assert!(error.contains("retry in 60 seconds"));
        assert!(!error.contains(GITHUB_TOKEN_ENV));

        let error =
            GitHubReleases::check_metadata_status(StatusCode::FORBIDDEN, &HeaderMap::new(), false)
                .expect_err("unrelated forbidden response");
        assert_eq!(error.to_string(), "HTTP 403 Forbidden");
    }

    #[test]
    fn latest_respects_prerelease_flag() {
        let src = FakeSource(vec![
            rel("v0.1.0", false),
            rel("v0.2.0", false),
            rel("v0.3.0-rc.1", true),
        ]);
        assert_eq!(src.latest(false).expect("stable").tag.to_string(), "v0.2.0");
        assert_eq!(
            src.latest(true).expect("pre").tag.to_string(),
            "v0.3.0-rc.1"
        );
        assert_eq!(
            src.by_tag("0.1.0").expect("by_tag").tag.to_string(),
            "v0.1.0"
        );
    }

    #[test]
    fn preview_tag_is_resolved_separately_and_extracts_commit_sha() {
        let preview = Release {
            tag: "preview".parse().expect("preview tag"),
            prerelease: true,
            target_commitish: Some("develop".to_owned()),
            body: Some("Rolling preview from `develop`.\ncommit: 4a7f610abcdef1234\n".to_owned()),
            assets: Vec::new(),
        };
        let src = FakeSource(vec![rel("v0.7.0", false), preview]);
        // SemVer latest ignores rolling `preview` even when `include_pre` is true.
        assert_eq!(src.latest(false).expect("stable").tag.to_string(), "v0.7.0");
        assert_eq!(src.latest(true).expect("pre").tag.to_string(), "v0.7.0");
        let resolved = src.latest_preview().expect("preview");
        assert_eq!(resolved.commit_sha().as_deref(), Some("4a7f610abcdef1234"));
        assert_eq!(resolved.short_commit().as_deref(), Some("4a7f610"));
        assert_eq!(resolved.display_label(), "preview (4a7f610)");
        assert!(commits_match("4a7f610", "4a7f610abcdef1234"));
        assert!(!commits_match("1234567", "4a7f610abcdef1234"));
    }

    #[test]
    fn sha256_verification_accepts_match_and_rejects_mismatch() {
        let payload = b"hello toly";
        let digest = Sha256::digest(payload);
        let hex = digest.iter().fold(String::new(), |mut acc, b| {
            use std::fmt::Write as _;
            let _ = write!(acc, "{b:02x}");
            acc
        });
        let sums = format!("{hex}  toly-x86_64-unknown-linux-gnu.tar.gz\n");
        verify_sha256(payload, &sums, "toly-x86_64-unknown-linux-gnu.tar.gz").expect("ok");
        assert!(verify_sha256(b"tampered", &sums, "toly-x86_64-unknown-linux-gnu.tar.gz").is_err());
        assert!(verify_sha256(payload, &sums, "missing.tar.gz").is_err());
    }

    #[test]
    fn extracts_binary_from_tar_gz_and_replaces_atomically() {
        let mut tar_buf = Vec::new();
        {
            let gz = GzEncoder::new(&mut tar_buf, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let data = b"#!/bin/sh\necho new\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "toly", &data[..])
                .expect("append");
            builder.into_inner().expect("gz").finish().expect("finish");
        }
        let extracted = extract_binary(&tar_buf, "toly").expect("extract");
        assert_eq!(extracted, b"#!/bin/sh\necho new\n");

        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("toly");
        fs::write(&target, b"old").expect("write old");
        replace_binary_atomically(&target, &extracted).expect("replace");
        assert_eq!(fs::read(&target).expect("read"), extracted);
    }
}
