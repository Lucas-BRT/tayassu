//! Task specification parsing, atomic task storage, and per-worktree locking.

use crate::atomic::{create_private_dir_all, write_atomic};
use crate::error::StoreError;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use toly_core::{AccountId, TaskId, TaskRecord, TaskState};

/// Supported `task.toml` schema version.
pub const TASK_SPEC_VERSION: u32 = 1;

/// Subdirectory under the XDG state directory holding per-task state.
const TASKS_DIR_NAME: &str = "tasks";

const TASK_TOML_FILE: &str = "task.toml";
const TASK_STATE_FILE: &str = "state.json";
const TASK_EVENTS_FILE: &str = "events.jsonl";
const TASK_STAGES_DIR: &str = "stages";

const DEFAULT_MAX_STAGES: u32 = 6;
const DEFAULT_MAX_ATTEMPTS_PER_STAGE: u32 = 2;
const DEFAULT_STAGE_TIMEOUT_SECS: u64 = 1800;
const DEFAULT_TOTAL_TIMEOUT_SECS: u64 = 7200;

/// FNV-1a 64-bit constants for deterministic worktree lock file names.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// Permission profile requested for agent stages in a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskPermissionProfile {
    ReadOnly,
    WorkspaceWrite,
}

/// Account routing allowlist for a task (`accounts` is required and has no default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRoutingSpec {
    pub accounts: Vec<AccountId>,
}

/// Sandbox and network permissions requested for task stages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPermissionsSpec {
    pub profile: TaskPermissionProfile,
    #[serde(default)]
    pub network: bool,
}

impl Default for TaskPermissionsSpec {
    fn default() -> Self {
        Self {
            profile: TaskPermissionProfile::WorkspaceWrite,
            network: false,
        }
    }
}

/// Execution limits for a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskLimitsSpec {
    #[serde(default = "default_max_stages")]
    pub max_stages: u32,
    #[serde(default = "default_max_attempts_per_stage")]
    pub max_attempts_per_stage: u32,
    #[serde(default = "default_stage_timeout_secs")]
    pub stage_timeout_secs: u64,
    #[serde(default = "default_total_timeout_secs")]
    pub total_timeout_secs: u64,
    #[serde(default)]
    pub max_cost_usd: Option<f64>,
}

impl Default for TaskLimitsSpec {
    fn default() -> Self {
        Self {
            max_stages: DEFAULT_MAX_STAGES,
            max_attempts_per_stage: DEFAULT_MAX_ATTEMPTS_PER_STAGE,
            stage_timeout_secs: DEFAULT_STAGE_TIMEOUT_SECS,
            total_timeout_secs: DEFAULT_TOTAL_TIMEOUT_SECS,
            max_cost_usd: None,
        }
    }
}

const fn default_max_stages() -> u32 {
    DEFAULT_MAX_STAGES
}
const fn default_max_attempts_per_stage() -> u32 {
    DEFAULT_MAX_ATTEMPTS_PER_STAGE
}
const fn default_stage_timeout_secs() -> u64 {
    DEFAULT_STAGE_TIMEOUT_SECS
}
const fn default_total_timeout_secs() -> u64 {
    DEFAULT_TOTAL_TIMEOUT_SECS
}

fn default_worktree() -> PathBuf {
    PathBuf::from(".")
}

/// A verification command executed by the controller after a `done` stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCheckSpec {
    pub name: String,
    pub command: Vec<String>,
}

/// Strictly parsed task specification (`task.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub version: u32,
    pub objective: String,
    pub done_when: String,
    #[serde(default = "default_worktree")]
    pub worktree: PathBuf,
    pub routing: TaskRoutingSpec,
    #[serde(default)]
    pub permissions: TaskPermissionsSpec,
    #[serde(default)]
    pub limits: TaskLimitsSpec,
    #[serde(default)]
    pub checks: Vec<TaskCheckSpec>,
}

impl TaskSpec {
    /// Parses and validates a strict TOML task specification.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ConfigParse`] on unknown keys or invalid TOML, or
    /// [`StoreError::InvalidTaskSpec`] on semantic errors (wrong version, empty accounts, etc.).
    pub fn parse_str(raw: &str, path: &Path) -> Result<Self, StoreError> {
        let spec: Self = toml::from_str(raw).map_err(|source| StoreError::ConfigParse {
            path: path.to_path_buf(),
            source,
        })?;
        spec.validate()?;
        Ok(spec)
    }

    /// Reads and validates a task specification file from disk.
    ///
    /// # Errors
    ///
    /// Returns I/O, TOML parse, or validation errors.
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        let raw = fs::read_to_string(path).map_err(|source| StoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse_str(&raw, path)
    }

    fn validate(&self) -> Result<(), StoreError> {
        if self.version != TASK_SPEC_VERSION {
            return Err(StoreError::InvalidTaskSpec(format!(
                "unsupported task version {} (expected {TASK_SPEC_VERSION})",
                self.version
            )));
        }
        if self.objective.trim().is_empty() {
            return Err(StoreError::InvalidTaskSpec(
                "objective must not be empty".to_owned(),
            ));
        }
        if self.done_when.trim().is_empty() {
            return Err(StoreError::InvalidTaskSpec(
                "done_when must not be empty".to_owned(),
            ));
        }
        if self.routing.accounts.is_empty() {
            return Err(StoreError::InvalidTaskSpec(
                "routing.accounts must list at least one allowed account".to_owned(),
            ));
        }
        if self.limits.max_stages == 0 || self.limits.max_attempts_per_stage == 0 {
            return Err(StoreError::InvalidTaskSpec(
                "limits.max_stages and limits.max_attempts_per_stage must be at least 1".to_owned(),
            ));
        }
        if self.limits.stage_timeout_secs == 0 || self.limits.total_timeout_secs == 0 {
            return Err(StoreError::InvalidTaskSpec(
                "limits.stage_timeout_secs and limits.total_timeout_secs must be positive"
                    .to_owned(),
            ));
        }
        if let Some(cost) = self.limits.max_cost_usd
            && (!cost.is_finite() || cost <= 0.0)
        {
            return Err(StoreError::InvalidTaskSpec(
                "limits.max_cost_usd must be a positive finite number".to_owned(),
            ));
        }
        for check in &self.checks {
            if check.name.trim().is_empty() || check.command.is_empty() {
                return Err(StoreError::InvalidTaskSpec(
                    "each check requires a non-empty name and command".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// One append-only event persisted in `events.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEvent {
    pub timestamp: DateTime<Utc>,
    pub state: TaskState,
    pub stage: u32,
    pub attempt: u32,
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Exclusive lock held for one canonical git worktree while a controller operates on it.
#[derive(Debug)]
pub struct WorktreeLock {
    _file: File,
}

/// Persistence store for staged tasks under `<state_dir>/tasks/`.
#[derive(Debug, Clone)]
pub struct TaskStore {
    root: PathBuf,
}

impl TaskStore {
    /// Creates a store rooted at `<state_dir>/tasks`.
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Self {
            root: state_dir.join(TASKS_DIR_NAME),
        }
    }

    /// Directory holding all persisted tasks.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Directory for a single task (`tasks/<id>/`).
    #[must_use]
    pub fn task_dir(&self, id: &TaskId) -> PathBuf {
        self.root.join(id.as_str())
    }

    /// Acquires a non-blocking exclusive lock for `canonical_worktree`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::WorktreeBusy`] if another controller already holds the lock.
    pub fn acquire_worktree_lock(
        &self,
        canonical_worktree: &Path,
    ) -> Result<WorktreeLock, StoreError> {
        create_private_dir_all(&self.root).map_err(|source| StoreError::Io {
            path: self.root.clone(),
            source,
        })?;
        let lock_path = self.root.join(worktree_lock_name(canonical_worktree));
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| StoreError::Io {
                path: lock_path.clone(),
                source,
            })?;
        match file.try_lock() {
            Ok(()) => Ok(WorktreeLock { _file: file }),
            Err(fs::TryLockError::WouldBlock) => Err(StoreError::WorktreeBusy {
                path: canonical_worktree.to_path_buf(),
            }),
            Err(fs::TryLockError::Error(source)) => Err(StoreError::Io {
                path: lock_path,
                source,
            }),
        }
    }

    /// Creates a new task directory (`0700`) with an immutable `task.toml`, initial
    /// `state.json`, `stages/` directory, and initial `events.jsonl` entry.
    ///
    /// # Errors
    ///
    /// Fails if the task already exists or if any write fails.
    pub fn create_task(
        &self,
        id: &TaskId,
        raw_toml: &str,
        spec: &TaskSpec,
        now: DateTime<Utc>,
    ) -> Result<TaskRecord, StoreError> {
        let dir = self.task_dir(id);
        create_private_dir_all(&self.root).map_err(|source| StoreError::Io {
            path: self.root.clone(),
            source,
        })?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            /// Allow access to task state only to its owner.
            const PRIVATE_TASK_DIR_MODE: u32 = 0o700;
            builder.mode(PRIVATE_TASK_DIR_MODE);
        }
        builder.create(&dir).map_err(|source| {
            if source.kind() == io::ErrorKind::AlreadyExists {
                StoreError::InvalidTaskSpec(format!("task '{id}' already exists"))
            } else {
                StoreError::Io {
                    path: dir.clone(),
                    source,
                }
            }
        })?;
        create_private_dir_all(&dir.join(TASK_STAGES_DIR)).map_err(|source| StoreError::Io {
            path: dir.join(TASK_STAGES_DIR),
            source,
        })?;

        write_atomic(&dir.join(TASK_TOML_FILE), raw_toml.as_bytes())?;
        let record = TaskRecord::new(
            id.clone(),
            spec.limits.max_stages,
            spec.limits.max_attempts_per_stage,
            now,
        );
        self.save_state(&record)?;
        self.append_event(
            id,
            &TaskEvent {
                timestamp: now,
                state: record.state,
                stage: record.stage,
                attempt: record.attempt,
                event: "created".to_owned(),
                detail: None,
            },
        )?;
        Ok(record)
    }

    /// Loads the immutable `task.toml` stored for `id`.
    ///
    /// # Errors
    ///
    /// Returns I/O or validation errors if the task does not exist or is corrupted.
    pub fn load_spec(&self, id: &TaskId) -> Result<TaskSpec, StoreError> {
        TaskSpec::load(&self.task_dir(id).join(TASK_TOML_FILE))
    }

    /// Loads `state.json` for `id`.
    ///
    /// # Errors
    ///
    /// Returns I/O or JSON parse errors.
    pub fn load_state(&self, id: &TaskId) -> Result<TaskRecord, StoreError> {
        let path = self.task_dir(id).join(TASK_STATE_FILE);
        let raw = fs::read_to_string(&path).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        serde_json::from_str(&raw).map_err(|source| StoreError::StateParse { path, source })
    }

    /// Atomically writes `state.json` for `record`.
    ///
    /// # Errors
    ///
    /// Returns serialization or atomic write errors.
    pub fn save_state(&self, record: &TaskRecord) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec_pretty(record)?;
        write_atomic(&self.task_dir(&record.id).join(TASK_STATE_FILE), &bytes)
    }

    /// Appends one transition event to `events.jsonl`.
    ///
    /// # Errors
    ///
    /// Returns serialization or I/O errors.
    pub fn append_event(&self, id: &TaskId, event: &TaskEvent) -> Result<(), StoreError> {
        let path = self.task_dir(id).join(TASK_EVENTS_FILE);
        let mut line = serde_json::to_string(event)?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|source| StoreError::Io {
                path: path.clone(),
                source,
            })?;
        file.write_all(line.as_bytes())
            .map_err(|source| StoreError::Io { path, source })
    }

    /// Writes a stage artifact (prompt, bounded output, parsed result, or worktree snapshot).
    ///
    /// # Errors
    ///
    /// Returns I/O errors if the stage directory or atomic write fails.
    pub fn save_stage_artifact(
        &self,
        id: &TaskId,
        stage: u32,
        filename: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, StoreError> {
        let stage_dir = self
            .task_dir(id)
            .join(TASK_STAGES_DIR)
            .join(stage.to_string());
        create_private_dir_all(&stage_dir).map_err(|source| StoreError::Io {
            path: stage_dir.clone(),
            source,
        })?;
        let target = stage_dir.join(filename);
        write_atomic(&target, bytes)?;
        Ok(target)
    }

    /// Lists all persisted tasks sorted by task id.
    ///
    /// # Errors
    ///
    /// Returns I/O or parse errors when reading task directories.
    pub fn list_tasks(&self) -> Result<Vec<TaskRecord>, StoreError> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(&self.root).map_err(|source| StoreError::Io {
            path: self.root.clone(),
            source,
        })?;
        let mut records = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| StoreError::Io {
                path: self.root.clone(),
                source,
            })?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Ok(id) = name.parse::<TaskId>()
                && path.join(TASK_STATE_FILE).exists()
            {
                records.push(self.load_state(&id)?);
            }
        }
        records.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(records)
    }

    /// Deletes a persisted task directory (`tasks/<id>/`).
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Io`] if removal fails.
    pub fn delete_task(&self, id: &TaskId) -> Result<(), StoreError> {
        let dir = self.task_dir(id);
        fs::remove_dir_all(&dir).map_err(|source| StoreError::Io { path: dir, source })
    }
}

fn worktree_lock_name(canonical_worktree: &Path) -> String {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in canonical_worktree.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!(".worktree-{hash:016x}.lock")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_toml() -> &'static str {
        r#"
version = 1
objective = "Add --json to toly where."
done_when = "The flag prints one JSON object."
worktree = "."

[routing]
accounts = ["claude-work", "codex-work"]

[permissions]
profile = "workspace-write"
network = false

[limits]
max_stages = 6
max_attempts_per_stage = 2
stage_timeout_secs = 1800
total_timeout_secs = 7200

[[checks]]
name = "tests"
command = ["cargo", "nextest", "run", "--locked", "--workspace"]
"#
    }

    #[test]
    fn task_spec_rejects_unknown_keys_and_empty_accounts() {
        let path = Path::new("task.toml");
        let spec = TaskSpec::parse_str(sample_toml(), path).expect("valid spec");
        assert_eq!(spec.routing.accounts.len(), 2);

        let unknown = format!("{}\nextra_key = true\n", sample_toml());
        assert!(TaskSpec::parse_str(&unknown, path).is_err());

        let no_accounts = r#"
version = 1
objective = "Obj"
done_when = "Done"

[routing]
accounts = []
"#;
        assert!(matches!(
            TaskSpec::parse_str(no_accounts, path),
            Err(StoreError::InvalidTaskSpec(_))
        ));
    }

    #[test]
    fn task_store_persists_state_events_and_enforces_worktree_lock() {
        let dir = TempDir::new().expect("tempdir");
        let store = TaskStore::new(dir.path());
        let id: TaskId = "task-alpha".parse().expect("id");
        let spec = TaskSpec::parse_str(sample_toml(), Path::new("task.toml")).expect("spec");
        let now = Utc::now();

        let _lock = store
            .acquire_worktree_lock(dir.path())
            .expect("first lock succeeds");
        assert!(matches!(
            store.acquire_worktree_lock(dir.path()),
            Err(StoreError::WorktreeBusy { .. })
        ));

        let created = store
            .create_task(&id, sample_toml(), &spec, now)
            .expect("create task");
        assert_eq!(created.state, TaskState::Ready);
        assert!(matches!(
            store.create_task(&id, sample_toml(), &spec, Utc::now()),
            Err(StoreError::InvalidTaskSpec(_))
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.task_dir(&id))
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }

        let loaded = store.load_state(&id).expect("load state");
        assert_eq!(loaded, created);
        assert_eq!(store.list_tasks().expect("list").len(), 1);

        store.delete_task(&id).expect("delete");
        assert_eq!(store.list_tasks().expect("list empty"), Vec::new());
    }
}
