use crate::error::ProviderError;
use crate::mirror::{BACKUP_SUFFIX, OTHER_LOGIN_ROOTS, data_roots_rel, mirror_plan, skip_roots};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

/// Subdirectory created inside a profile directory when isolating via fake `HOME`.
pub const FAKE_HOME_SUBDIR: &str = "home";

/// Default dotfile/config entries symlinked from the real `$HOME` into a fake `HOME` profile.
pub const DEFAULT_SHARED_HOME_LINKS: &[&str] =
    &[".gitconfig", ".ssh", ".config/gh", ".cargo", ".rustup"];

/// Config file (relative to the fake `HOME`) where `opencode` stores its managed-service port.
pub const OPENCODE_SERVICE_CONFIG: &str = ".config/opencode/service.json";

/// JSON key holding the managed-service port inside [`OPENCODE_SERVICE_CONFIG`].
const SERVICE_PORT_KEY: &str = "port";

/// File extension of seed files that can be reduced to selected keys.
const TOML_EXTENSION: &str = "toml";

/// Advisory lock file inside each profile directory serializing `prepare()` mutations.
const PROFILE_LOCK_FILE: &str = ".toly-profile.lock";

/// Manifest tracking symlinks created by `toly` so removed config entries are cleaned up.
const MANAGED_LINKS_MANIFEST: &str = ".toly-links.json";

/// The same manifest as written while the application was called `tayassu`.
const LEGACY_LINKS_MANIFEST: &str = ".tayassu-links.json";

/// Restrictive Unix directory mode (`rwx------`) applied to newly created profile directories.
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

/// Restrictive Unix file mode (`rw-------`) applied to generated profile JSON files.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

/// Environment variable name for the user home directory.
pub const ENV_HOME: &str = "HOME";

/// Environment variable name for the XDG config directory.
pub const ENV_XDG_CONFIG_HOME: &str = "XDG_CONFIG_HOME";

/// Environment variable name for the XDG data directory.
pub const ENV_XDG_DATA_HOME: &str = "XDG_DATA_HOME";

/// Environment variable name for the XDG state directory.
pub const ENV_XDG_STATE_HOME: &str = "XDG_STATE_HOME";

/// Environment variable name for the XDG cache directory.
pub const ENV_XDG_CACHE_HOME: &str = "XDG_CACHE_HOME";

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

/// Concrete filesystem path and environment overrides prepared for one account run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileEnvironment {
    /// Root directory owned by this account profile.
    pub profile_dir: PathBuf,
    /// Strategy used to isolate this profile.
    pub strategy: IsolationStrategy,
    /// Environment key/value overrides injected into the spawned CLI process.
    pub env_vars: Vec<(String, String)>,
    /// Ambient host environment variables removed before launching the spawned CLI process.
    pub env_remove: Vec<String>,
    /// Dedicated managed-service port written into the fake `HOME` when the CLI binds a fixed port.
    pub service_port: Option<u16>,
    /// Extra mapped symlinks created under [`Self::state_root`] (e.g. for `NativeEnvVar` skills).
    pub extra_links: Vec<SharedLink>,
    /// Selective non-auth JSON merges applied during [`Self::prepare`].
    pub json_merges: Vec<JsonKeyMerge>,
    /// Non-JSON config files copied once from `$HOME` when absent in [`Self::state_root`].
    pub seed_files: Vec<SharedLink>,
    /// Whether `prepare` mirrors the real home into a `FakeHome` profile.
    pub mirror: bool,
    /// When set, TOML [`Self::seed_files`] keep only these top-level keys.
    pub seed_toml_keys: Option<&'static [&'static str]>,
    /// Real-home login locations that no `FakeHome` link may expose. Empty means unchecked.
    pub login_paths: Vec<String>,
    /// Whether a mirror link leaves an existing profile entry alone instead of moving it to a
    /// backup.
    pub keep_profile_entries: bool,
}

impl ProfileEnvironment {
    /// Builds a [`ProfileEnvironment`] for `profile_dir` and `strategy`.
    #[must_use]
    pub fn new(profile_dir: PathBuf, strategy: IsolationStrategy) -> Self {
        let env_vars = match &strategy {
            IsolationStrategy::NativeEnvVar { var_name } => {
                vec![((*var_name).to_owned(), profile_dir.display().to_string())]
            }
            IsolationStrategy::FakeHome { .. } => {
                let fake_home = profile_dir.join(FAKE_HOME_SUBDIR);
                vec![
                    (ENV_HOME.to_owned(), fake_home.display().to_string()),
                    (
                        ENV_XDG_CONFIG_HOME.to_owned(),
                        fake_home.join(".config").display().to_string(),
                    ),
                    (
                        ENV_XDG_DATA_HOME.to_owned(),
                        fake_home.join(".local/share").display().to_string(),
                    ),
                    (
                        ENV_XDG_STATE_HOME.to_owned(),
                        fake_home.join(".local/state").display().to_string(),
                    ),
                    (
                        ENV_XDG_CACHE_HOME.to_owned(),
                        fake_home.join(".cache").display().to_string(),
                    ),
                ]
            }
        };

        Self {
            profile_dir,
            strategy,
            env_vars,
            env_remove: Vec::new(),
            service_port: None,
            extra_links: Vec::new(),
            json_merges: Vec::new(),
            seed_files: Vec::new(),
            mirror: false,
            seed_toml_keys: None,
            login_paths: Vec::new(),
            keep_profile_entries: false,
        }
    }

    /// Marks ambient host environment variables to unset when spawning this profile.
    #[must_use]
    pub fn with_removed_env<I, S>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.env_remove.extend(vars.into_iter().map(Into::into));
        self
    }

    /// Appends extra environment variable overrides injected when spawning this profile.
    #[must_use]
    pub fn with_env<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.env_vars
            .extend(vars.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// Sets the managed-service port persisted into the fake `HOME` by [`Self::prepare`].
    #[must_use]
    pub fn with_service_port(mut self, port: u16) -> Self {
        self.service_port = Some(port);
        self
    }

    /// Attaches mapped symlinks (such as `skills/`, `commands/`, `CLAUDE.md`) for [`Self::prepare`].
    #[must_use]
    pub fn with_extra_links(mut self, links: Vec<SharedLink>) -> Self {
        self.extra_links = links;
        self
    }

    /// Attaches selective JSON merges (such as `mcpServers`) for [`Self::prepare`].
    #[must_use]
    pub fn with_json_merges(mut self, merges: Vec<JsonKeyMerge>) -> Self {
        self.json_merges = merges;
        self
    }

    /// Attaches fallback non-JSON config files copied when missing in [`Self::state_root`].
    #[must_use]
    pub fn with_seed_files(mut self, files: Vec<SharedLink>) -> Self {
        self.seed_files = files;
        self
    }

    /// Enables mirroring the real home into this profile (`FakeHome` only).
    #[must_use]
    pub fn with_mirror(mut self, mirror: bool) -> Self {
        self.mirror = mirror;
        self
    }

    /// Restricts TOML seed files to `keys` when given.
    #[must_use]
    pub fn with_seed_toml_keys(mut self, keys: Option<&'static [&'static str]>) -> Self {
        self.seed_toml_keys = keys;
        self
    }

    /// Sets the real-home login locations that no `FakeHome` link may expose.
    #[must_use]
    pub fn with_login_paths<I, S>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.login_paths = paths.into_iter().map(Into::into).collect();
        self
    }

    /// Makes mirroring keep every existing profile entry and also leave out the login paths.
    #[must_use]
    pub fn with_kept_profile_entries(mut self, keep: bool) -> Self {
        self.keep_profile_entries = keep;
        self
    }

    /// Rejects `FakeHome` links that contain, or sit inside, a login location or the `toly`
    /// data root.
    fn ensure_links_keep_logins_private(&self, real_home: &Path) -> Result<(), ProviderError> {
        let IsolationStrategy::FakeHome { shared_links } = &self.strategy else {
            return Ok(());
        };
        if self.login_paths.is_empty() {
            return Ok(());
        }
        let data_roots = data_roots_rel(&self.profile_dir, real_home);
        for link in shared_links {
            let path = validate_relative_link(link)?;
            let exposes_login = self
                .login_paths
                .iter()
                .map(Path::new)
                .chain(data_roots.iter().map(PathBuf::as_path))
                .any(|login| path.starts_with(login) || login.starts_with(path));
            if exposes_login {
                return Err(ProviderError::SharedLinkExposesLogin { path: link.clone() });
            }
        }
        Ok(())
    }

    /// Returns all configured [`SharedLink`] mappings for this profile.
    #[must_use]
    pub fn all_shared_links(&self) -> Vec<SharedLink> {
        let mut all = Vec::new();
        if let IsolationStrategy::FakeHome { shared_links } = &self.strategy {
            all.extend(shared_links.iter().cloned().map(SharedLink::same));
        }
        all.extend(self.extra_links.iter().cloned());
        all
    }

    /// Returns the filesystem root where provider credentials and state live for this profile.
    #[must_use]
    pub fn state_root(&self) -> PathBuf {
        match self.strategy {
            IsolationStrategy::NativeEnvVar { .. } => self.profile_dir.clone(),
            IsolationStrategy::FakeHome { .. } => self.profile_dir.join(FAKE_HOME_SUBDIR),
        }
    }

    /// Applies this profile's environment removals and overrides to `command`.
    pub fn apply_to_command(&self, command: &mut std::process::Command) {
        for key in &self.env_remove {
            command.env_remove(key);
        }
        for (key, value) in &self.env_vars {
            command.env(key, value);
        }
    }

    /// Ensures the profile directory exists, reconciles shared symlinks, seeds missing configs,
    /// and merges shared non-auth JSON keys under an exclusive per-profile lock.
    ///
    /// Returns what the user should be told: entries moved aside or left uncopied.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError`] if path validation, locking, directory creation, or I/O fails.
    pub fn prepare(&self, real_home: &Path) -> Result<Vec<String>, ProviderError> {
        self.ensure_links_keep_logins_private(real_home)?;
        let mut links = self.all_shared_links();
        let mut mirrored = BTreeSet::new();
        if self.mirror && matches!(self.strategy, IsolationStrategy::FakeHome { .. }) {
            let mut skip = skip_roots(&self.profile_dir, real_home);
            for link in &links {
                skip.push(validate_relative_link(&link.dest_rel)?.to_path_buf());
            }
            if self.keep_profile_entries {
                for login in self.login_paths.iter().map(String::as_str) {
                    skip.push(validate_relative_link(login)?.to_path_buf());
                }
                skip.extend(OTHER_LOGIN_ROOTS.iter().map(PathBuf::from));
            }
            for link in mirror_plan(real_home, &skip) {
                // Only entries listed here may replace a profile entry, after a backup.
                if !self.keep_profile_entries {
                    mirrored.insert(link.dest_rel.clone());
                }
                links.push(link);
            }
        }
        for link in &links {
            validate_relative_link(&link.source_rel)?;
            validate_relative_link(&link.dest_rel)?;
        }

        create_private_dir_all(&self.profile_dir)?;
        let _lock = acquire_profile_lock(&self.profile_dir.join(PROFILE_LOCK_FILE))?;

        let state_root = self.state_root();
        create_private_dir_all(&state_root)?;

        let mut notices = Vec::new();
        reconcile_symlinks(
            &self.profile_dir,
            &state_root,
            real_home,
            &links,
            &mirrored,
            &mut notices,
        )?;
        seed_missing_files(
            &state_root,
            real_home,
            &self.seed_files,
            self.seed_toml_keys,
            &mut notices,
        )?;
        for merge in &self.json_merges {
            merge_json_keys(&state_root, real_home, merge)?;
        }

        if let Some(port) = self.service_port {
            write_service_port(&state_root.join(OPENCODE_SERVICE_CONFIG), port)?;
        }

        Ok(notices)
    }
}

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

fn acquire_profile_lock(lock_path: &Path) -> Result<fs::File, ProviderError> {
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

fn reconcile_symlinks(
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

fn seed_missing_files(
    state_root: &Path,
    real_home: &Path,
    seed_files: &[SharedLink],
    toml_keys: Option<&[&str]>,
    notices: &mut Vec<String>,
) -> Result<(), ProviderError> {
    for seed in seed_files {
        let src_rel = validate_relative_link(&seed.source_rel)?;
        let dst_rel = validate_relative_link(&seed.dest_rel)?;
        let source_path = real_home.join(src_rel);
        let dest_path = state_root.join(dst_rel);
        if !source_path.is_file() || dest_path.symlink_metadata().is_ok() {
            continue;
        }
        let mut bytes = fs::read(&source_path).map_err(|source| ProviderError::Io {
            path: source_path.clone(),
            source,
        })?;
        if let Some(keys) = toml_keys
            && dst_rel.extension().is_some_and(|ext| ext == TOML_EXTENSION)
        {
            let Some(filtered) = filter_toml_keys(&bytes, keys) else {
                // The parse error is not logged: it quotes the file, which can hold tokens.
                notices.push(format!(
                    "did not copy '{}': it is not valid TOML",
                    source_path.display()
                ));
                continue;
            };
            bytes = filtered;
        }
        write_bytes_atomic(&dest_path, &bytes)?;
    }
    Ok(())
}

/// Returns the TOML document in `bytes` reduced to the top-level `keys`, or `None` when it
/// cannot be parsed.
fn filter_toml_keys(bytes: &[u8], keys: &[&str]) -> Option<Vec<u8>> {
    let mut table: toml::Table = toml::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
    table.retain(|key, _| keys.contains(&key));
    toml::to_string_pretty(&table).ok().map(String::into_bytes)
}

fn merge_json_keys(
    state_root: &Path,
    real_home: &Path,
    merge: &JsonKeyMerge,
) -> Result<(), ProviderError> {
    let src_rel = validate_relative_link(merge.source_rel)?;
    let dst_rel = validate_relative_link(merge.dest_rel)?;
    let source_path = real_home.join(src_rel);
    if !source_path.is_file() {
        return Ok(());
    }
    let Ok(raw_source) = fs::read_to_string(&source_path) else {
        return Ok(());
    };
    let Ok(serde_json::Value::Object(source_map)) = serde_json::from_str(&raw_source) else {
        return Ok(());
    };

    let mut extracted = serde_json::Map::new();
    for &key in merge.keys {
        if let Some(val) = source_map.get(key) {
            let non_trivial = match val {
                serde_json::Value::Null => false,
                serde_json::Value::Object(map) => !map.is_empty(),
                serde_json::Value::Array(arr) => !arr.is_empty(),
                _ => true,
            };
            if non_trivial {
                extracted.insert(key.to_owned(), val.clone());
            }
        }
    }
    if extracted.is_empty() {
        return Ok(());
    }

    let dest_path = state_root.join(dst_rel);
    let mut dest_map = match dest_path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_symlink() => return Ok(()),
        Ok(meta) if meta.is_file() => {
            let raw_dest = fs::read_to_string(&dest_path).map_err(|source| ProviderError::Io {
                path: dest_path.clone(),
                source,
            })?;
            let Ok(serde_json::Value::Object(existing)) = serde_json::from_str(&raw_dest) else {
                // Preserve non-object or custom placeholder files without failing profile prep.
                return Ok(());
            };
            existing
        }
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !merge.create_if_missing {
                return Ok(());
            }
            serde_json::Map::new()
        }
        Err(source) => {
            return Err(ProviderError::Io {
                path: dest_path,
                source,
            });
        }
    };

    let mut changed = false;
    for (key, host_val) in extracted {
        match (dest_map.get_mut(&key), host_val) {
            (Some(serde_json::Value::Object(dst_sub)), serde_json::Value::Object(src_sub)) => {
                for (sub_k, sub_v) in src_sub {
                    if !dst_sub.contains_key(&sub_k) {
                        dst_sub.insert(sub_k, sub_v);
                        changed = true;
                    }
                }
            }
            (None, val) => {
                dest_map.insert(key, val);
                changed = true;
            }
            _ => {}
        }
    }

    if changed {
        let serialized = serde_json::to_vec_pretty(&dest_map).map_err(|err| ProviderError::Io {
            path: dest_path.clone(),
            source: err.into(),
        })?;
        write_bytes_atomic(&dest_path, &serialized)?;
    }

    Ok(())
}

/// Writes `port` into the service config at `path`, keeping any existing port or other keys.
fn write_service_port(path: &Path, port: u16) -> Result<(), ProviderError> {
    let io_err = |source| ProviderError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut config: serde_json::Map<String, serde_json::Value> = match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|err| io_err(err.into()))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(err) => return Err(io_err(err)),
    };
    if config.contains_key(SERVICE_PORT_KEY) {
        return Ok(());
    }
    config.insert(SERVICE_PORT_KEY.to_owned(), port.into());
    let body = serde_json::to_vec_pretty(&config).map_err(|e| io_err(e.into()))?;
    write_bytes_atomic(path, &body)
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

#[cfg(test)]
mod service_config_tests {
    use super::*;

    /// Managed port used in configuration fixtures.
    const TEST_PORT: u16 = 50_000;

    #[test]
    fn invalid_service_config_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        for invalid in ["{", "[]", "null"] {
            fs::write(&path, invalid).unwrap();
            assert!(write_service_port(&path, TEST_PORT).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn adding_port_preserves_existing_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        fs::write(&path, r#"{"enabled":false}"#).unwrap();
        write_service_port(&path, TEST_PORT).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({"enabled": false, "port": TEST_PORT})
        );
    }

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
