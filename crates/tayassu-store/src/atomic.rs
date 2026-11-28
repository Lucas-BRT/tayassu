use crate::error::StoreError;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

/// Restrictive Unix directory mode (`rwx------`) applied when creating new storage directories.
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

/// Restrictive Unix file mode (`rw-------`) applied to persisted config and state files.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

/// Creates `dir` (and parents), tightening leaf permissions to `0700` when newly created on Unix.
///
/// # Errors
///
/// Returns any underlying I/O error if directory creation fails.
pub fn create_private_dir_all(dir: &Path) -> std::io::Result<()> {
    let existed = dir.exists();
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(PRIVATE_DIR_MODE));
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(())
}

/// Writes `bytes` to a unique sibling temp file, syncs it, and atomically renames it over `target`.
///
/// # Errors
///
/// Returns [`StoreError::Io`] if directory creation, file writing, sync, or rename fails.
pub fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let io_error = |source| StoreError::Io {
        path: target.to_path_buf(),
        source,
    };

    create_private_dir_all(parent).map_err(io_error)?;
    let mut file = NamedTempFile::new_in(parent).map_err(io_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))
            .map_err(io_error)?;
    }
    file.write_all(bytes).map_err(io_error)?;
    file.as_file().sync_all().map_err(io_error)?;
    file.persist(target)
        .map_err(|error| io_error(error.error))?;
    Ok(())
}

/// Exclusive advisory file lock guarding concurrent modifications to a persisted file.
pub struct FileLock {
    _file: File,
}

impl FileLock {
    /// Acquires an exclusive advisory OS lock on `lock_path`, creating parent directories if needed.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Io`] if opening or locking `lock_path` fails.
    pub fn acquire(lock_path: PathBuf) -> Result<Self, StoreError> {
        if let Some(parent) = lock_path.parent() {
            create_private_dir_all(parent).map_err(|source| StoreError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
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
        file.lock().map_err(|source| StoreError::Io {
            path: lock_path,
            source,
        })?;
        Ok(Self { _file: file })
    }
}

/// Serialization format used by [`Persistable`] documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageFormat {
    /// Pretty-printed TOML configuration.
    Toml,
    /// Pretty-printed JSON state.
    Json,
}

/// Common load, atomic save, and locked read-modify-write behaviour for persisted store types.
pub trait Persistable: Sized + Default + Serialize + DeserializeOwned {
    /// Wire format used on disk.
    const FORMAT: StorageFormat;

    /// Sibling lock filename used for synchronized updates (when applicable).
    const LOCK_FILE_NAME: &'static str = ".tayassu.lock";

    /// Loads the value from `path`, returning [`Default::default`] when `path` does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] on I/O or parse failure.
    fn load_file(path: &Path) -> Result<Self, StoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|source| StoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        match Self::FORMAT {
            StorageFormat::Toml => toml::from_str(&raw).map_err(|source| StoreError::ConfigParse {
                path: path.to_path_buf(),
                source,
            }),
            StorageFormat::Json => {
                serde_json::from_str(&raw).map_err(|source| StoreError::StateParse {
                    path: path.to_path_buf(),
                    source,
                })
            }
        }
    }

    /// Serializes `self` and writes it atomically to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] on serialization or I/O failure.
    fn save_file_atomic(&self, path: &Path) -> Result<(), StoreError> {
        match Self::FORMAT {
            StorageFormat::Toml => {
                let serialized = toml::to_string_pretty(self)?;
                write_atomic(path, serialized.as_bytes())
            }
            StorageFormat::Json => {
                let serialized = serde_json::to_vec_pretty(self)?;
                write_atomic(path, &serialized)
            }
        }
    }

    /// Acquires the sibling file lock, loads the latest value, applies `mutate`, and saves it.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if locking, loading, or saving fails.
    fn update_file_locked<T, F>(path: &Path, mutate: F) -> Result<(Self, T), StoreError>
    where
        F: FnOnce(&mut Self) -> T,
    {
        let _lock = FileLock::acquire(path.with_file_name(Self::LOCK_FILE_NAME))?;
        let mut current = Self::load_file(path)?;
        let out = mutate(&mut current);
        current.save_file_atomic(path)?;
        Ok((current, out))
    }
}
