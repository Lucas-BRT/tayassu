//! How the running version stands against the published ones.

use crate::release::registry::{
    ReleaseSource, commits_match, current_build_commit, current_channel, current_version,
};
use anyhow::Result;
use toly_store::UpdateChannel;

/// The newest release next to the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseCheck {
    /// Tag of the newest release.
    pub(crate) latest: String,
    pub(crate) is_newer: bool,
}

/// The newest stable release of `source` next to the running version.
#[cfg(test)]
pub(crate) fn check_latest(source: &dyn ReleaseSource) -> Result<ReleaseCheck> {
    check_latest_for(source, UpdateChannel::Stable)
}

/// The newest release on `channel` next to the running binary.
pub(crate) fn check_latest_for(
    source: &dyn ReleaseSource,
    channel: UpdateChannel,
) -> Result<ReleaseCheck> {
    match channel {
        UpdateChannel::Preview => {
            let release = source.latest_preview()?;
            let same_commit = current_channel() == UpdateChannel::Preview
                && current_build_commit()
                    .zip(release.commit_sha())
                    .is_some_and(|(cur, remote)| commits_match(cur, &remote));
            Ok(ReleaseCheck {
                is_newer: !same_commit,
                latest: release.tag.to_string(),
            })
        }
        UpdateChannel::Stable => {
            let release = source.latest(false)?;
            let current = current_version()?;
            let is_newer = current_channel() == UpdateChannel::Preview
                || release.tag.version().is_some_and(|ver| *ver > current);
            Ok(ReleaseCheck {
                is_newer,
                latest: release.tag.to_string(),
            })
        }
    }
}
