use crate::atomic::{Persistable, StorageFormat};
use crate::config::AutocompactSettings;
use crate::error::StoreError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use toly_core::ChainName;
use toly_core::{AccountId, ProviderKind, SelectionPolicy};

/// Per-repository policy filename discovered upward from the working directory.
pub const PROJECT_CONFIG_FILE_NAME: &str = ".toly.toml";

/// The name the project file had while toly was tayassu. It is read where a directory
/// has no [`PROJECT_CONFIG_FILE_NAME`]: `toly migrate` cannot find every project.
const LEGACY_PROJECT_CONFIG_FILE_NAME: &str = ".tayassu.toml";

/// Git repository marker stopping upward `.toly.toml` discovery at repository boundaries.
const GIT_MARKER_NAME: &str = ".git";

/// World-writable permission bit (`o+w`) rejected on project config files and directories.
#[cfg(unix)]
const WORLD_WRITABLE_MASK: u32 = 0o002;

/// Optional per-project overrides loaded from `.toly.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// Optional default routing policy for this repository.
    #[serde(default)]
    pub default_policy: Option<SelectionPolicy>,
    /// Optional default fallback chain name for this repository.
    #[serde(default)]
    pub fallback_chain: Option<ChainName>,
    /// Preferred account id per provider (e.g. `claude = "claude-work"`).
    #[serde(default)]
    pub preferred_accounts: BTreeMap<String, AccountId>,
    /// Optional per-project autocompact/telemetry preference (cannot escalate above global).
    #[serde(default)]
    pub autocompact: Option<AutocompactSettings>,
}

impl Persistable for ProjectConfig {
    const FORMAT: StorageFormat = StorageFormat::Toml;
}

impl ProjectConfig {
    /// Walks upward from `start_dir` looking for `.toly.toml`, or the file of the former
    /// name where there is none, within trusted directories owned by the current user,
    /// stopping at `.git`, `$HOME`, or untrusted parent directories. The path returned
    /// says which file was read.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Io`] or [`StoreError::ConfigParse`] if a trusted file is invalid.
    pub fn discover(start_dir: &Path) -> Result<Option<(PathBuf, Self)>, StoreError> {
        let mut current = Some(start_dir);
        let current_uid = current_process_uid();
        while let Some(dir) = current {
            if !is_trusted_path(dir, current_uid) {
                break;
            }
            let mut candidate = dir.join(PROJECT_CONFIG_FILE_NAME);
            // A file under the present name decides, even one that is not trusted.
            if candidate.symlink_metadata().is_err() {
                candidate = dir.join(LEGACY_PROJECT_CONFIG_FILE_NAME);
            }
            if candidate.is_file() && is_trusted_path(&candidate, current_uid) {
                let raw = fs::read_to_string(&candidate).map_err(|source| StoreError::Io {
                    path: candidate.clone(),
                    source,
                })?;
                let parsed: Self =
                    toml::from_str(&raw).map_err(|source| StoreError::ConfigParse {
                        path: candidate.clone(),
                        source,
                    })?;
                return Ok(Some((candidate, parsed)));
            }
            if dir.join(GIT_MARKER_NAME).exists() {
                break;
            }
            current = dir.parent();
        }
        Ok(None)
    }

    /// Returns the preferred account id configured for `provider`, if any.
    #[must_use]
    pub fn preferred_account_for(&self, provider: ProviderKind) -> Option<&AccountId> {
        self.preferred_accounts.get(provider.as_str())
    }

    /// Atomically writes this project configuration to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ConfigSerialize`] or [`StoreError::Io`].
    pub fn save_atomic(&self, path: &Path) -> Result<(), StoreError> {
        self.save_file_atomic(path)
    }
}

#[cfg(unix)]
fn current_process_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata("/proc/self")
        .ok()
        .map(|meta| meta.uid())
        .or_else(|| {
            std::env::var_os("HOME")
                .and_then(|home| fs::metadata(home).ok())
                .map(|meta| meta.uid())
        })
}

#[cfg(not(unix))]
fn current_process_uid() -> Option<u32> {
    None
}

#[cfg(unix)]
fn is_trusted_path(path: &Path, expected_uid: Option<u32>) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.permissions().mode() & WORLD_WRITABLE_MASK != 0 {
        return false;
    }
    expected_uid.is_none_or(|uid| meta.uid() == uid)
}

#[cfg(not(unix))]
fn is_trusted_path(_path: &Path, _expected_uid: Option<u32>) -> bool {
    true
}
