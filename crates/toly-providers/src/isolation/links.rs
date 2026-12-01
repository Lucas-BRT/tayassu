//! The links from a profile to what it shares.

use crate::error::ProviderError;
use crate::isolation::files::{create_private_dir_all, write_bytes_atomic};
use crate::isolation::strategy::{SharedLink, validate_relative_link};
use crate::mirror::BACKUP_SUFFIX;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Manifest tracking symlinks created by `toly` so removed config entries are cleaned up.
const MANAGED_LINKS_MANIFEST: &str = ".toly-links.json";

/// The same manifest as written while the application was called `tayassu`.
const LEGACY_LINKS_MANIFEST: &str = ".tayassu-links.json";

pub(in crate::isolation) fn reconcile_symlinks(
    profile_dir: &Path,
    state_root: &Path,
    real_home: &Path,
    links: &[SharedLink],
    mirrored: &BTreeSet<String>,
    notices: &mut Vec<String>,
) -> Result<(), ProviderError> {
    let manifest_path = profile_dir.join(MANAGED_LINKS_MANIFEST);
    let legacy_manifest = profile_dir.join(LEGACY_LINKS_MANIFEST);
    let previous: BTreeSet<String> = fs::read_to_string(&manifest_path)
        .or_else(|_| fs::read_to_string(&legacy_manifest))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();

    let desired_dests: BTreeSet<String> = links
        .iter()
        .map(|link| validate_relative_link(&link.dest_rel).map(|p| p.display().to_string()))
        .collect::<Result<_, _>>()?;

    for stale_rel in previous.difference(&desired_dests) {
        if let Ok(rel_path) = validate_relative_link(stale_rel) {
            let candidate = state_root.join(rel_path);
            if candidate
                .symlink_metadata()
                .is_ok_and(|meta| meta.file_type().is_symlink())
            {
                let _ = fs::remove_file(&candidate);
            }
        }
    }

    let mut active_managed = BTreeSet::new();
    for link in links {
        let src_rel = validate_relative_link(&link.source_rel)?;
        let dst_rel = validate_relative_link(&link.dest_rel)?;
        let source_path = real_home.join(src_rel);
        let link_path = state_root.join(dst_rel);

        if !source_path.exists() {
            if link_path
                .symlink_metadata()
                .is_ok_and(|meta| meta.file_type().is_symlink())
            {
                active_managed.insert(dst_rel.display().to_string());
            }
            continue;
        }

        match link_path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target_matches = fs::read_link(&link_path).is_ok_and(|cur| cur == source_path);
                if !target_matches {
                    fs::remove_file(&link_path).map_err(|source| ProviderError::Io {
                        path: link_path.clone(),
                        source,
                    })?;
                    create_symlink(&source_path, &link_path)?;
                }
                active_managed.insert(dst_rel.display().to_string());
            }
            Ok(meta) if meta.file_type().is_dir() && is_dir_empty(&link_path) => {
                fs::remove_dir(&link_path).map_err(|source| ProviderError::Io {
                    path: link_path.clone(),
                    source,
                })?;
                create_symlink(&source_path, &link_path)?;
                active_managed.insert(dst_rel.display().to_string());
            }
            Ok(_) if mirrored.contains(&dst_rel.display().to_string()) => {
                if !move_aside(&link_path, notices)? {
                    continue;
                }
                create_symlink(&source_path, &link_path)?;
                active_managed.insert(dst_rel.display().to_string());
            }
            Ok(_) => {
                // Preserve non-empty user/provider directory or regular file already in place.
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = link_path.parent() {
                    create_private_dir_all(parent)?;
                }
                create_symlink(&source_path, &link_path)?;
                active_managed.insert(dst_rel.display().to_string());
            }
            Err(source) => {
                return Err(ProviderError::Io {
                    path: link_path,
                    source,
                });
            }
        }
    }

    if active_managed != previous
        && let Ok(serialized) = serde_json::to_vec_pretty(&active_managed)
    {
        write_bytes_atomic(&manifest_path, &serialized)?;
    }

    Ok(())
}

/// Makes room for a mirror link by keeping the entry in its place as a backup. `false`
/// when a backup is already there, so that the entry has to stay.
fn move_aside(path: &Path, notices: &mut Vec<String>) -> Result<bool, ProviderError> {
    let mut backup = path.to_path_buf().into_os_string();
    backup.push(BACKUP_SUFFIX);
    let backup = PathBuf::from(backup);
    if backup.symlink_metadata().is_ok() {
        notices.push(format!(
            "left '{}' in place instead of linking it: a backup of it already exists",
            path.display()
        ));
        return Ok(false);
    }
    fs::rename(path, &backup).map_err(|source| ProviderError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    notices.push(format!(
        "moved '{}' to '{}' to link the shared one",
        path.display(),
        backup.display()
    ));
    Ok(true)
}

fn is_dir_empty(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

#[cfg(unix)]
fn create_symlink(source: &Path, link: &Path) -> Result<(), ProviderError> {
    std::os::unix::fs::symlink(source, link).map_err(|err| ProviderError::Io {
        path: link.to_path_buf(),
        source: err,
    })
}

#[cfg(not(unix))]
fn create_symlink(_source: &Path, _link: &Path) -> Result<(), ProviderError> {
    Ok(())
}
