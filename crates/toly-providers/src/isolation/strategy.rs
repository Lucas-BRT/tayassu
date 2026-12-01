//! What a profile keeps apart and what it shares.

use crate::error::ProviderError;
use std::path::{Component, Path};

/// Subdirectory created inside a profile directory when isolating via fake `HOME`.
pub const FAKE_HOME_SUBDIR: &str = "home";

/// Default dotfile/config entries symlinked from the real `$HOME` into a fake `HOME` profile.
pub const DEFAULT_SHARED_HOME_LINKS: &[&str] =
    &[".gitconfig", ".ssh", ".config/gh", ".cargo", ".rustup"];

/// One symlink mapping a relative path under the real `$HOME` into a profile's state root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedLink {
    /// Source path relative to the real host `$HOME`.
    pub source_rel: String,
    /// Destination path relative to [`ProfileEnvironment::state_root`].
    pub dest_rel: String,
}

impl SharedLink {
    /// Creates a 1:1 relative symlink (`source_rel == dest_rel`), used in `FakeHome` profiles.
    #[must_use]
    pub fn same(rel: impl Into<String>) -> Self {
        let rel = rel.into();
        Self {
            source_rel: rel.clone(),
            dest_rel: rel,
        }
    }

    /// Creates a mapped symlink from `$HOME/<source_rel>` to `<state_root>/<dest_rel>`.
    #[must_use]
    pub fn mapped(source_rel: impl Into<String>, dest_rel: impl Into<String>) -> Self {
        Self {
            source_rel: source_rel.into(),
            dest_rel: dest_rel.into(),
        }
    }
}

/// Selective non-auth JSON key merge from a host config file into an isolated profile file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonKeyMerge {
    /// Source JSON file relative to the real host `$HOME`.
    pub source_rel: &'static str,
    /// Destination JSON file relative to [`ProfileEnvironment::state_root`].
    pub dest_rel: &'static str,
    /// Top-level JSON keys safe to synchronize from host (never credential keys).
    pub keys: &'static [&'static str],
    /// Whether to create `dest_rel` when missing if at least one key exists in `source_rel`.
    pub create_if_missing: bool,
}

/// Validates that `raw` is a non-empty, normalized relative path without `..` or root prefixes.
///
/// # Errors
///
/// Returns [`ProviderError::UnsafeSharedLink`] if `raw` is empty, absolute, or contains `.`/`..`.
pub fn validate_relative_link(raw: &str) -> Result<&Path, ProviderError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProviderError::UnsafeSharedLink {
            path: raw.to_owned(),
            reason: "path cannot be empty",
        });
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(ProviderError::UnsafeSharedLink {
            path: raw.to_owned(),
            reason: "absolute paths are not allowed",
        });
    }
    let mut saw_normal = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => saw_normal = true,
            Component::ParentDir => {
                return Err(ProviderError::UnsafeSharedLink {
                    path: raw.to_owned(),
                    reason: "parent directory traversal ('..') is not allowed",
                });
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ProviderError::UnsafeSharedLink {
                    path: raw.to_owned(),
                    reason: "non-normal path components are not allowed",
                });
            }
        }
    }
    if !saw_normal {
        return Err(ProviderError::UnsafeSharedLink {
            path: raw.to_owned(),
            reason: "path must contain at least one normal segment",
        });
    }
    Ok(path)
}

/// How a provider isolates one account's credentials and session state on Linux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IsolationStrategy {
    /// Provider natively supports a dedicated config/home environment variable.
    NativeEnvVar {
        /// Environment variable set to the profile directory.
        var_name: &'static str,
    },
    /// Provider reads credentials from `$HOME`; isolate via a dedicated fake `HOME` directory.
    FakeHome {
        /// Relative paths under the real `$HOME` to symlink into the fake `HOME`.
        shared_links: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_shared_link_paths() {
        for bad in ["", "   ", "/etc/passwd", "../secret", "a/../../b", "./dot"] {
            assert!(
                matches!(
                    validate_relative_link(bad),
                    Err(ProviderError::UnsafeSharedLink { .. })
                ),
                "expected '{bad}' to be rejected"
            );
        }
        assert!(validate_relative_link(".config/gh").is_ok());
    }
}
