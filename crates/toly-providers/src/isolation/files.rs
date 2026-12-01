//! Private directories and files, the profile lock and writes in one step.

use crate::error::ProviderError;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use tempfile::NamedTempFile;

/// Advisory lock file inside each profile directory serializing `prepare()` mutations.
pub(in crate::isolation) const PROFILE_LOCK_FILE: &str = ".toly-profile.lock";

/// Restrictive Unix directory mode (`rwx------`) applied to newly created profile directories.
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

/// Restrictive Unix file mode (`rw-------`) applied to generated profile JSON files.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

pub(crate) fn create_private_dir_all(dir: &Path) -> Result<(), ProviderError> {
    let existed = dir.exists();
    fs::create_dir_all(dir).map_err(|source| ProviderError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(PRIVATE_DIR_MODE));
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(())
}

pub(in crate::isolation) fn acquire_profile_lock(
    lock_path: &Path,
) -> Result<fs::File, ProviderError> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|source| ProviderError::Io {
            path: lock_path.to_path_buf(),
            source,
        })?;
    file.lock().map_err(|source| ProviderError::Io {
        path: lock_path.to_path_buf(),
        source,
    })?;
    Ok(file)
}

/// Replaces the content of `path` with `bytes` in one step, readable by its owner only.
///
/// # Errors
///
/// Returns [`ProviderError::Io`] if the file cannot be written.
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), ProviderError> {
    let io_err = |source| ProviderError::Io {
        path: path.to_path_buf(),
        source,
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    create_private_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(io_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))
            .map_err(io_err)?;
    }
    tmp.write_all(bytes).map_err(io_err)?;
    tmp.as_file().sync_all().map_err(io_err)?;
    tmp.persist(path).map_err(|err| io_err(err.error))?;
    Ok(())
}
