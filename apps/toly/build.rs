//! Emits build channel, git commit, and display version metadata for `toly`.

use std::env;
use std::process::Command;

/// Environment variable selecting the release channel at build time (`stable` or `preview`).
const ENV_RELEASE_CHANNEL: &str = "TOLY_RELEASE_CHANNEL";
/// Environment variable overriding the compiled git commit SHA (used in CI release workflows).
const ENV_BUILD_COMMIT: &str = "TOLY_BUILD_COMMIT";
/// Canonical preview channel identifier.
const PREVIEW_CHANNEL: &str = "preview";
/// Canonical stable channel identifier.
const STABLE_CHANNEL: &str = "stable";
/// Number of leading hex characters shown in preview display versions.
const SHORT_COMMIT_LEN: usize = 7;

fn main() {
    println!("cargo:rerun-if-env-changed={ENV_RELEASE_CHANNEL}");
    println!("cargo:rerun-if-env-changed={ENV_BUILD_COMMIT}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");

    let channel = env::var(ENV_RELEASE_CHANNEL)
        .ok()
        .map(|raw| raw.trim().to_ascii_lowercase())
        .filter(|val| val == PREVIEW_CHANNEL)
        .unwrap_or_else(|| STABLE_CHANNEL.to_owned());

    let commit = env::var(ENV_BUILD_COMMIT)
        .ok()
        .map(|raw| raw.trim().to_ascii_lowercase())
        .filter(|val| !val.is_empty())
        .or_else(git_head_sha)
        .unwrap_or_default();

    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let display_version = if channel == PREVIEW_CHANNEL {
        let short: String = commit.chars().take(SHORT_COMMIT_LEN).collect();
        if short.is_empty() {
            format!("{pkg_version}-{PREVIEW_CHANNEL}")
        } else {
            format!("{pkg_version}-{PREVIEW_CHANNEL}.{short}")
        }
    } else {
        pkg_version
    };

    println!("cargo:rustc-env=TOLY_RELEASE_CHANNEL={channel}");
    println!("cargo:rustc-env=TOLY_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=TOLY_DISPLAY_VERSION={display_version}");
}

fn git_head_sha() -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8(output.stdout).ok()?;
    let trimmed = sha.trim().to_ascii_lowercase();
    (!trimmed.is_empty()).then_some(trimmed)
}
