//! How much a folder holds, to say it before deleting it.

use std::fs;
use std::path::{Path, PathBuf};

/// Most entries looked at, so that a huge folder cannot freeze the interface.
const MAX_ENTRIES: usize = 100_000;

/// The bytes of the files under `folder` and whether some were left out, because there
/// are too many or one could not be read. Links are not followed, as deleting the
/// folder removes them and not what they point to. A missing folder holds nothing.
pub(crate) fn measure(folder: &Path) -> (u64, bool) {
    measure_up_to(folder, MAX_ENTRIES)
}

fn measure_up_to(folder: &Path, mut entries_left: usize) -> (u64, bool) {
    let (mut bytes, mut partial) = (0_u64, false);
    let mut pending: Vec<PathBuf> = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                partial |= error.kind() != std::io::ErrorKind::NotFound;
                continue;
            }
        };
        for entry in entries {
            if entries_left == 0 {
                return (bytes, true);
            }
            entries_left -= 1;
            // The metadata of a directory entry is that of a link itself.
            match entry.and_then(|entry| Ok((entry.path(), entry.metadata()?))) {
                Ok((path, metadata)) if metadata.is_dir() => pending.push(path),
                Ok((_, metadata)) if metadata.is_file() => {
                    bytes = bytes.saturating_add(metadata.len());
                }
                Ok(_) => {}
                Err(_) => partial = true,
            }
        }
    }
    (bytes, partial)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn counts_files_below_and_not_what_links_point_to() {
        let root = tempfile::tempdir().expect("temp dir");
        let (folder, outside) = (root.path().join("folder"), root.path().join("outside"));
        fs::create_dir_all(folder.join("below")).expect("folders");
        fs::create_dir(&outside).expect("outside");
        fs::write(folder.join("a"), [0; 3]).expect("file");
        fs::write(folder.join("below/b"), [0; 4]).expect("file");
        fs::write(outside.join("c"), [0; 100]).expect("file");
        std::os::unix::fs::symlink(&outside, folder.join("link")).expect("link");

        assert_eq!(measure(&folder), (7, false));
        assert!(measure_up_to(&folder, 1).1);
        assert_eq!(measure(&root.path().join("missing")), (0, false));
    }
}
