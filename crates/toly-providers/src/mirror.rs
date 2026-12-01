//! Home mirroring: symlink everything in the real `$HOME` into a fake-`HOME` profile except
//! harness-owned roots (credentials/state that must stay per profile) and private roots.

use crate::isolation::SharedLink;
use std::fs;
use std::path::{Path, PathBuf};
use toly_core::RelativeLink;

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

/// Provider logins outside [`OWNED_ROOTS`], left out of the home shared with new accounts.
pub const OTHER_LOGIN_ROOTS: &[&str] = &[".config/anthropic"];

/// Roots kept private per profile so per-account data never leaks between accounts.
pub const PRIVATE_ROOTS: &[&str] = &[".cache", ".local/state", ".config/toly", ".config/tayassu"];

/// Directory name of the `toly` data root; everything below it (all profiles) is never mirrored.
const TOLY_DIR: &str = "toly";

/// Data root name used while the application was called `tayassu`. A migration leaves a
/// link there, so it leads to the same profiles.
const LEGACY_DATA_DIR: &str = "tayassu";

/// Suffix appended to a pre-existing profile entry moved aside when a mirror link replaces it.
pub const BACKUP_SUFFIX: &str = ".toly-backup";

/// Suffix of backups made while the application was called `tayassu`.
const LEGACY_BACKUP_SUFFIX: &str = ".tayassu-backup";

/// Whether `name` is an entry that mirroring moved aside.
fn is_backup(name: &str) -> bool {
    name.ends_with(BACKUP_SUFFIX) || name.ends_with(LEGACY_BACKUP_SUFFIX)
}

/// Every relative path under `real_home` that leads to the data root holding `profile_dir`.
#[must_use]
pub fn data_roots_rel(profile_dir: &Path, real_home: &Path) -> Vec<PathBuf> {
    let Some(root) = data_root_rel(profile_dir, real_home) else {
        return Vec::new();
    };
    let legacy = root
        .file_name()
        .is_some_and(|name| name == TOLY_DIR)
        .then(|| root.with_file_name(LEGACY_DATA_DIR));
    std::iter::once(root).chain(legacy).collect()
}

/// Returns the relative path under `real_home` holding the whole `toly` data root, if
/// `profile_dir` lives under `real_home`.
#[must_use]
pub fn data_root_rel(profile_dir: &Path, real_home: &Path) -> Option<PathBuf> {
    let rel = profile_dir.strip_prefix(real_home).ok()?;
    let mut out = PathBuf::new();
    for component in rel.components() {
        out.push(component);
        if component.as_os_str() == TOLY_DIR {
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
    if let Ok(real_home) = real_home.canonicalize() {
        walk(&real_home, Path::new(""), skip, &mut out);
    }
    out
}

/// Skip list for a profile: owned and private roots plus the `toly` data root.
#[must_use]
pub fn skip_roots(profile_dir: &Path, real_home: &Path) -> Vec<PathBuf> {
    let mut skip: Vec<PathBuf> = OWNED_ROOTS
        .iter()
        .chain(PRIVATE_ROOTS)
        .map(PathBuf::from)
        .collect();
    skip.extend(data_roots_rel(profile_dir, real_home));
    skip
}

/// Directories (relative to a profile's state root) scanned for mirror backups.
const BACKUP_SCAN_DIRS: &[&str] = &["", ".config", ".local/share"];

/// Lists entries moved aside as `*.toly-backup` inside a profile's state root.
#[must_use]
pub fn find_backups(state_root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in BACKUP_SCAN_DIRS {
        let Ok(entries) = fs::read_dir(state_root.join(dir)) else {
            continue;
        };
        found.extend(
            entries
                .flatten()
                .filter(|entry| is_backup(&entry.file_name().to_string_lossy()))
                .map(|entry| entry.path()),
        );
    }
    found.sort();
    found
}

fn walk(real_home: &Path, rel: &Path, skip: &[PathBuf], out: &mut Vec<SharedLink>) {
    let Ok(entries) = fs::read_dir(real_home.join(rel)) else {
        return;
    };
    let mut names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
    names.sort();
    for name in names {
        let child = rel.join(&name);
        if skip.contains(&child) || is_backup(&name.to_string_lossy()) {
            continue;
        }
        let source = real_home.join(&child);
        let Ok(metadata) = source.symlink_metadata() else {
            continue;
        };
        if skip.iter().any(|root| root.starts_with(&child)) {
            if metadata.is_dir() {
                walk(real_home, &child, skip, out);
            }
            continue;
        }
        if metadata.is_symlink()
            && !source.canonicalize().is_ok_and(|target| {
                skip.iter().all(|root| {
                    let excluded = real_home.join(root);
                    !paths_overlap(&target, &excluded)
                        && !excluded
                            .canonicalize()
                            .is_ok_and(|resolved| paths_overlap(&target, &resolved))
                })
            })
        {
            continue;
        }
        if let Some(link) = child
            .to_str()
            .and_then(|text| text.parse::<RelativeLink>().ok())
        {
            out.push(SharedLink::same(link));
        }
    }
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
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
            ".local/share/toly/profiles/a/home",
            ".local/state/x",
            ".cache/y",
            ".claude",
            "Projects",
        ] {
            fs::create_dir_all(home.path().join(dir)).expect("mkdir");
        }
        fs::write(home.path().join(".gitconfig"), "").expect("file");
        let profile = home.path().join(".local/share/toly/profiles/a");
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
    fn preserves_explicit_destinations_and_skips_aliases_to_excluded_roots() {
        let home = tempdir().expect("home");
        for dir in [".local/bin", ".local/tools", ".claude/private", ".cache"] {
            fs::create_dir_all(home.path().join(dir)).expect("mkdir");
        }
        for (target, name) in [
            (".claude/private", "auth-alias"),
            ("auth-alias", "second-alias"),
            (".", "home-alias"),
            (".local/tools", "tools-alias"),
            ("missing", "broken-alias"),
        ] {
            std::os::unix::fs::symlink(target, home.path().join(name)).expect("symlink");
        }
        let profile = home.path().join(".local/share/toly/profiles/a");
        let mut skip = skip_roots(&profile, home.path());
        skip.push(PathBuf::from(".local/bin"));
        let plan = mirror_plan(home.path(), &skip);
        assert_eq!(dests(&plan), [".local/tools", "tools-alias"]);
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
    fn excludes_whole_toly_data_root() {
        let home = Path::new("/h");
        let profile = home.join(".local/share/toly/profiles/a");
        assert_eq!(
            data_root_rel(&profile, home),
            Some(PathBuf::from(".local/share/toly"))
        );
        assert_eq!(
            data_root_rel(Path::new("/x/p/a"), home),
            None,
            "outside home"
        );
    }

    fn mirrored_env(home: &Path) -> crate::isolation::ProfileEnvironment {
        crate::isolation::ProfileEnvironment::new(
            home.join(".local/share/toly/profiles/agy/a"),
            crate::isolation::IsolationStrategy::FakeHome {
                shared_links: Vec::new(),
            },
        )
        .with_mirror(true)
    }

    #[test]
    fn prepare_mirrors_adopts_new_entries_and_backs_up_conflicts() {
        let home = tempdir().expect("home");
        fs::create_dir_all(home.path().join(".local/share/ai-memory")).expect("mkdir");
        fs::write(home.path().join(".local/share/ai-memory/token"), "t").expect("token");
        fs::create_dir_all(home.path().join(".gemini")).expect("mkdir");
        let env = mirrored_env(home.path());
        let root = env.state_root();
        fs::create_dir_all(root.join(".local/share/ai-memory/logs")).expect("legacy");
        fs::write(root.join(".local/share/ai-memory/logs/x"), "log").expect("legacy file");

        // The user's own entry is moved, so they are told, log or no log.
        let notices = env.prepare(home.path()).expect("prepare");
        assert!(
            matches!(notices.as_slice(), [moved] if moved.starts_with("moved '")),
            "{notices:?}"
        );
        let link = root.join(".local/share/ai-memory");
        assert!(link.symlink_metadata().expect("meta").is_symlink());
        assert_eq!(fs::read_to_string(link.join("token")).expect("token"), "t");
        let backup = root.join(format!(".local/share/ai-memory{BACKUP_SUFFIX}/logs/x"));
        assert_eq!(fs::read_to_string(backup).expect("backup"), "log");
        assert_eq!(find_backups(&root).len(), 1);
        assert!(
            root.join(".gemini").symlink_metadata().is_err(),
            "owned root linked"
        );

        fs::write(home.path().join("new-file"), "n").expect("new");
        env.prepare(home.path()).expect("re-prepare");
        assert_eq!(fs::read_to_string(root.join("new-file")).expect("new"), "n");
    }

    #[test]
    fn mirror_disabled_links_nothing_extra() {
        let home = tempdir().expect("home");
        fs::write(home.path().join("file"), "").expect("file");
        let env = mirrored_env(home.path()).with_mirror(false);
        env.prepare(home.path()).expect("prepare");
        assert!(env.state_root().join("file").symlink_metadata().is_err());
    }
}
