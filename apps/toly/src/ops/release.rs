//! How the running version stands against the published ones.

use crate::release::registry::{ReleaseSource, current_version};
use anyhow::Result;

/// The newest release next to the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseCheck {
    /// Tag of the newest release.
    pub(crate) latest: String,
    pub(crate) is_newer: bool,
}

/// The newest release of `source` next to the running version.
pub(crate) fn check_latest(source: &dyn ReleaseSource) -> Result<ReleaseCheck> {
    let release = source.latest(false)?;
    Ok(ReleaseCheck {
        is_newer: *release.tag.version() > current_version()?,
        latest: release.tag.to_string(),
    })
}
