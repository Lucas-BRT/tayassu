//! Home mirroring: symlink everything in the real `$HOME` into a fake-`HOME` profile except
//! harness-owned roots (credentials/state that must stay per profile) and private roots.

use crate::isolation::SharedLink;
use std::fs;
use std::path::{Path, PathBuf};

/// Roots owned by a harness (union of all adapters). Never mirrored: they hold per-account
/// credentials or state, so each profile keeps its own copy.
pub const OWNED_ROOTS: &[&str] = &[
    ".claude",
    ".claude.json",
    ".codex",
    ".copilot",
    ".gemini",
    ".config/antigravity",
    ".config/github-copilot",
    ".config/opencode",
    ".local/share/keyrings",
    ".local/share/opencode",
];

/// Roots kept private per profile so per-account data never leaks between accounts.
pub const PRIVATE_ROOTS: &[&str] = &[".cache", ".local/state", ".config/tayassu"];

/// Directory name of the `tayassu` data root; everything below it (all profiles) is never mirrored.
const TAYASSU_DIR: &str = "tayassu";

/// Suffix appended to a pre-existing profile entry moved aside when a mirror link replaces it.
pub const BACKUP_SUFFIX: &str = ".tayassu-backup";

/// Returns the relative path under `real_home` holding the whole `tayassu` data root, if
/// `profile_dir` lives under `real_home`.
#[must_use]
pub fn data_root_rel(profile_dir: &Path, real_home: &Path) -> Option<PathBuf> {
    let rel = profile_dir.strip_prefix(real_home).ok()?;
    let mut out = PathBuf::new();
    for component in rel.components() {
        out.push(component);
        if component.as_os_str() == TAYASSU_DIR {
            return Some(out);
        }
    }
    rel.parent().map(Path::to_path_buf)
}

/// Builds the 1:1 symlink plan mirroring `real_home` minus `skip` roots. Directories that contain
/// a skipped root are recreated and mirrored entry by entry; everything else is linked whole.
#[must_use]
pub fn mirror_plan(real_home: &Path, skip: &[PathBuf]) -> Vec<SharedLink> {
    let mut out = Vec::new();
    walk(real_home, Path::new(""), skip, &mut out);
    out
}

/// Skip list for a profile: owned and private roots plus the `tayassu` data root.
#[must_use]
pub fn skip_roots(profile_dir: &Path, real_home: &Path) -> Vec<PathBuf> {
    let mut skip: Vec<PathBuf> = OWNED_ROOTS
        .iter()
        .chain(PRIVATE_ROOTS)
        .map(PathBuf::from)
        .collect();
    skip.extend(data_root_rel(profile_dir, real_home));
    skip
}

fn walk(real_home: &Path, rel: &Path, skip: &[PathBuf], out: &mut Vec<SharedLink>) {
    let Ok(entries) = fs::read_dir(real_home.join(rel)) else {
        return;
    };
    let mut names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
    names.sort();
    for name in names {
        let child = rel.join(&name);
        if skip.contains(&child) || name.to_string_lossy().ends_with(BACKUP_SUFFIX) {
            continue;
        }
        let is_real_dir = real_home
            .join(&child)
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_dir());
        if is_real_dir && skip.iter().any(|root| root.starts_with(&child)) {
            walk(real_home, &child, skip, out);
        } else if let Some(text) = child.to_str() {
            out.push(SharedLink::same(text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn dests(plan: &[SharedLink]) -> Vec<&str> {
        plan.iter().map(|link| link.dest_rel.as_str()).collect()
    }

    #[test]
    fn mirrors_unowned_and_expands_containers() {
        let home = tempdir().expect("home");
        for dir in [
            ".config/gh",
            ".config/opencode",
            ".local/share/ai-memory",
            ".local/share/opencode",
            ".local/share/tayassu/profiles/a/home",
            ".local/state/x",
            ".cache/y",
            ".claude",
            "Projects",
        ] {
            fs::create_dir_all(home.path().join(dir)).expect("mkdir");
        }
        fs::write(home.path().join(".gitconfig"), "").expect("file");
        let profile = home.path().join(".local/share/tayassu/profiles/a");
        let plan = mirror_plan(home.path(), &skip_roots(&profile, home.path()));
        assert_eq!(
            dests(&plan),
            [
                ".config/gh",
                ".gitconfig",
                ".local/share/ai-memory",
                "Projects"
            ]
        );
    }

    #[test]
    fn never_mirrors_owned_or_private_roots() {
        let home = tempdir().expect("home");
        for root in OWNED_ROOTS.iter().chain(PRIVATE_ROOTS) {
            let path = home.path().join(root);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(&path, "").expect("file");
        }
        let profile = home.path().join("elsewhere/profile");
        let plan = mirror_plan(home.path(), &skip_roots(&profile, home.path()));
        assert!(plan.is_empty(), "unexpected links: {:?}", dests(&plan));
    }

    #[test]
    fn excludes_whole_tayassu_data_root() {
        let home = Path::new("/h");
        let profile = home.join(".local/share/tayassu/profiles/a");
        assert_eq!(
            data_root_rel(&profile, home),
            Some(PathBuf::from(".local/share/tayassu"))
        );
        assert_eq!(
            data_root_rel(Path::new("/x/p/a"), home),
            None,
            "outside home"
        );
    }
}
