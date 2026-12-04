use crate::atomic::{FileLock, Persistable, StorageFormat};
use crate::error::StoreError;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use toly_core::{AccountId, AccountStatus, ProviderKind, StatusLookup};

/// Current schema version written to `state.json`.
pub const STATE_SCHEMA_VERSION: u32 = 1;

/// Lock filename sibling to `state.json` guarding concurrent read-modify-write updates.
const STATE_LOCK_FILE_NAME: &str = "state.lock";

/// Persisted quota, cooldown, and per-directory session state (`state.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeState {
    /// Forward-compatibility schema version.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Per-account quota snapshots, active cooldowns, and active session counts.
    #[serde(default)]
    pub statuses: Vec<AccountStatus>,
    /// Last account used per `<cwd>::<provider>` key to support `--continue`/`--resume`.
    #[serde(default)]
    pub last_account_by_cwd: BTreeMap<String, AccountId>,
    /// Timestamp of the last completed autocompact calibration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_calibrated_at: Option<DateTime<Utc>>,
}

const fn default_schema_version() -> u32 {
    STATE_SCHEMA_VERSION
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            statuses: Vec::new(),
            last_account_by_cwd: BTreeMap::new(),
            last_calibrated_at: None,
        }
    }
}

impl Persistable for RuntimeState {
    const FORMAT: StorageFormat = StorageFormat::Json;
    const LOCK_FILE_NAME: &'static str = STATE_LOCK_FILE_NAME;
}

impl StatusLookup for RuntimeState {
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus> {
        self.statuses.status_for(account_id)
    }
}

impl RuntimeState {
    /// Loads `state.json` from `path`, returning an empty state if the file does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Io`] or [`StoreError::StateParse`] on read/parse failures.
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        Self::load_file(path)
    }

    /// Atomically writes this runtime state to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StateSerialize`] or [`StoreError::Io`].
    pub fn save_atomic(&self, path: &Path) -> Result<(), StoreError> {
        self.save_file_atomic(path)
    }

    /// Acquires an exclusive OS file lock on `state.lock`, reloads `state.json`, applies `mutate`,
    /// and atomically writes the updated state back to disk.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if locking, loading, or saving fails.
    pub fn update_locked<T, F>(path: &Path, mutate: F) -> Result<(Self, T), StoreError>
    where
        F: FnOnce(&mut Self) -> T,
    {
        Self::update_file_locked(path, mutate)
    }

    /// Loads the latest state and runs an operation while holding its exclusive lock.
    ///
    /// Nothing is saved afterwards, so the operation may delete the state directory.
    ///
    /// # Errors
    ///
    /// Returns lock, load or operation errors.
    pub fn with_current_locked<T, E>(
        path: &Path,
        operation: impl FnOnce(Self) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        let _lock = FileLock::acquire(path.with_file_name(STATE_LOCK_FILE_NAME))?;
        operation(Self::load(path)?)
    }

    /// Looks up the runtime status for `account_id`.
    #[must_use]
    pub fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus> {
        self.statuses.as_slice().status_for(account_id)
    }

    /// Returns a mutable reference to `account_id`'s status, creating an empty entry if absent.
    pub fn status_for_mut(&mut self, account_id: &AccountId) -> &mut AccountStatus {
        if let Some(pos) = self
            .statuses
            .iter()
            .position(|status| &status.account_id == account_id)
        {
            return &mut self.statuses[pos];
        }
        self.statuses.push(AccountStatus::empty(account_id.clone()));
        let last = self.statuses.len() - 1;
        &mut self.statuses[last]
    }

    /// Removes all runtime status and per-directory resume entries referencing `account_id`.
    pub fn remove_account(&mut self, account_id: &AccountId) {
        self.statuses
            .retain(|status| &status.account_id != account_id);
        self.last_account_by_cwd
            .retain(|_, mapped_id| mapped_id != account_id);
    }

    /// Records the last account used in `cwd` for `provider`.
    pub fn record_cwd_account(
        &mut self,
        cwd: &Path,
        provider: ProviderKind,
        account_id: AccountId,
    ) {
        let key = cwd_provider_key(cwd, provider);
        self.last_account_by_cwd.insert(key, account_id);
    }

    /// Looks up the last account used in `cwd` for `provider`.
    #[must_use]
    pub fn last_cwd_account(&self, cwd: &Path, provider: ProviderKind) -> Option<&AccountId> {
        let canonical = cwd_provider_key(cwd, provider);
        self.last_account_by_cwd.get(&canonical).or_else(|| {
            self.last_account_by_cwd
                .get(&raw_cwd_provider_key(cwd, provider))
        })
    }
}

fn cwd_provider_key(cwd: &Path, provider: ProviderKind) -> String {
    let resolved = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    raw_cwd_provider_key(&resolved, provider)
}

fn raw_cwd_provider_key(cwd: &Path, provider: ProviderKind) -> String {
    format!("{}::{}", cwd.display(), provider)
}

#[cfg(test)]
mod tests;
