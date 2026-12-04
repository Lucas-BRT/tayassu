//! The profile of one account and how a command is run in it.

use crate::error::ProviderError;
use crate::isolation::files::{PROFILE_LOCK_FILE, acquire_profile_lock, create_private_dir_all};
use crate::isolation::links::reconcile_symlinks;
use crate::isolation::seed::{
    OPENCODE_SERVICE_CONFIG, merge_json_keys, merge_toml_keys, seed_missing_files,
    write_service_port,
};
use crate::isolation::strategy::{
    FAKE_HOME_SUBDIR, IsolationStrategy, JsonKeyMerge, SharedLink, TomlKeyMerge,
};
use crate::mirror::{OTHER_LOGIN_ROOTS, data_roots_rel, mirror_plan, skip_roots};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use toly_core::{RelativeLink, ShareBetweenAccounts};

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
    /// Selective non-auth TOML merges applied during [`Self::prepare`].
    pub toml_merges: Vec<TomlKeyMerge>,
    /// Atomic policy controlling which non-auth config categories are merged.
    pub share_between_accounts: ShareBetweenAccounts,
    /// Non-JSON config files copied once from `$HOME` when absent in [`Self::state_root`].
    pub seed_files: Vec<SharedLink>,
    /// Whether `prepare` mirrors the real home into a `FakeHome` profile.
    pub mirror: bool,
    /// When set, TOML [`Self::seed_files`] keep only these top-level keys.
    pub seed_toml_keys: Option<&'static [&'static str]>,
    /// Real-home login locations that no `FakeHome` link may expose. Empty means unchecked.
    pub login_paths: Vec<RelativeLink>,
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
            toml_merges: Vec::new(),
            share_between_accounts: ShareBetweenAccounts::all(),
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

    /// Attaches selective TOML merges (such as `features` and `mcp_servers`) for [`Self::prepare`].
    #[must_use]
    pub fn with_toml_merges(mut self, merges: Vec<TomlKeyMerge>) -> Self {
        self.toml_merges = merges;
        self
    }

    /// Sets which non-auth config categories are merged from the real host home.
    #[must_use]
    pub fn with_share_between_accounts(mut self, share: ShareBetweenAccounts) -> Self {
        self.share_between_accounts = share;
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
    pub fn with_login_paths(mut self, paths: impl IntoIterator<Item = RelativeLink>) -> Self {
        self.login_paths = paths.into_iter().collect();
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
            let path = link.as_path();
            let exposes_login = self
                .login_paths
                .iter()
                .map(RelativeLink::as_path)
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
                skip.push(link.dest_rel.as_path().to_path_buf());
            }
            if self.keep_profile_entries {
                for login in &self.login_paths {
                    skip.push(login.as_path().to_path_buf());
                }
                skip.extend(OTHER_LOGIN_ROOTS.iter().map(PathBuf::from));
            }
            for link in mirror_plan(real_home, &skip) {
                // Only entries listed here may replace a profile entry, after a backup.
                if !self.keep_profile_entries {
                    mirrored.insert(link.dest_rel.to_string());
                }
                links.push(link);
            }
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
        if self.share_between_accounts.enabled {
            for merge in &self.json_merges {
                merge_json_keys(&state_root, real_home, merge, self.share_between_accounts)?;
            }
            for merge in &self.toml_merges {
                merge_toml_keys(&state_root, real_home, merge, self.share_between_accounts)?;
            }
        }

        if let Some(port) = self.service_port {
            write_service_port(&state_root.join(OPENCODE_SERVICE_CONFIG), port)?;
        }

        Ok(notices)
    }
}
