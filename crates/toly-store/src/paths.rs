use crate::error::StoreError;
use std::env;
use std::path::{Path, PathBuf};

/// Application directory name used under XDG base directories.
pub const APP_DIR_NAME: &str = "toly";

/// Directory name used while the application was called `tayassu`.
pub const LEGACY_APP_DIR_NAME: &str = "tayassu";

/// Configuration filename stored under `$XDG_CONFIG_HOME/toly/`.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// Runtime state filename stored under `$XDG_STATE_HOME/toly/`.
pub const STATE_FILE_NAME: &str = "state.json";

/// Persisted telemetry history filename stored under `$XDG_STATE_HOME/toly/`.
pub const TELEMETRY_FILE_NAME: &str = "telemetry.json";

/// Profiles subdirectory stored under `$XDG_DATA_HOME/toly/`.
pub const PROFILES_DIR_NAME: &str = "profiles";

/// Internal env var preserving the real host `$HOME` across isolated `FakeHome` child sessions.
pub const ENV_HOST_HOME: &str = "TOLY_HOST_HOME";

/// Internal env var preserving the real host `config.toml` path across `FakeHome` child sessions.
pub const ENV_HOST_CONFIG_FILE: &str = "TOLY_HOST_CONFIG_FILE";

/// Internal env var preserving the real host `state.json` path across `FakeHome` child sessions.
pub const ENV_HOST_STATE_FILE: &str = "TOLY_HOST_STATE_FILE";

/// Internal env var preserving the real host `telemetry.json` path across `FakeHome` child sessions.
pub const ENV_HOST_TELEMETRY_FILE: &str = "TOLY_HOST_TELEMETRY_FILE";

/// Internal env var preserving the real host `profiles/` root across `FakeHome` child sessions.
pub const ENV_HOST_PROFILES_DIR: &str = "TOLY_HOST_PROFILES_DIR";

const ENV_HOME: &str = "HOME";
const ENV_XDG_CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const ENV_XDG_STATE_HOME: &str = "XDG_STATE_HOME";
const ENV_XDG_DATA_HOME: &str = "XDG_DATA_HOME";

/// Resolved XDG filesystem layout for `toly`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdgPaths {
    /// Real user `$HOME` directory.
    pub home_dir: PathBuf,
    /// Path to `config.toml`.
    pub config_file: PathBuf,
    /// Path to `state.json`.
    pub state_file: PathBuf,
    /// Path to `telemetry.json`.
    pub telemetry_file: PathBuf,
    /// Root directory containing per-account isolated profiles.
    pub profiles_dir: PathBuf,
}

impl XdgPaths {
    /// Resolves XDG paths from the current process environment, preferring preserved host paths
    /// when invoked inside an isolated `FakeHome` child session.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::MissingHomeDir`] if `HOME` is unset or empty.
    pub fn from_env() -> Result<Self, StoreError> {
        let home_dir = non_empty_env_path(ENV_HOST_HOME)
            .or_else(|| non_empty_env_path(ENV_HOME))
            .ok_or(StoreError::MissingHomeDir)?;

        let config_root = env_path_or(ENV_XDG_CONFIG_HOME, &home_dir.join(".config"));
        let state_root = env_path_or(ENV_XDG_STATE_HOME, &home_dir.join(".local/state"));
        let data_root = env_path_or(ENV_XDG_DATA_HOME, &home_dir.join(".local/share"));

        let config_file = non_empty_env_path(ENV_HOST_CONFIG_FILE)
            .unwrap_or_else(|| config_root.join(APP_DIR_NAME).join(CONFIG_FILE_NAME));
        let state_file = non_empty_env_path(ENV_HOST_STATE_FILE)
            .unwrap_or_else(|| state_root.join(APP_DIR_NAME).join(STATE_FILE_NAME));
        let telemetry_file = non_empty_env_path(ENV_HOST_TELEMETRY_FILE)
            .unwrap_or_else(|| state_root.join(APP_DIR_NAME).join(TELEMETRY_FILE_NAME));
        let profiles_dir = non_empty_env_path(ENV_HOST_PROFILES_DIR)
            .unwrap_or_else(|| data_root.join(APP_DIR_NAME).join(PROFILES_DIR_NAME));

        Ok(Self {
            home_dir,
            config_file,
            state_file,
            telemetry_file,
            profiles_dir,
        })
    }

    /// Environment pairs exported to spawned agent processes so nested `toly` invocations
    /// still resolve the host configuration and state instead of a `FakeHome` directory.
    #[must_use]
    pub fn host_preservation_env(&self) -> [(&'static str, &Path); 5] {
        [
            (ENV_HOST_HOME, &self.home_dir),
            (ENV_HOST_CONFIG_FILE, &self.config_file),
            (ENV_HOST_STATE_FILE, &self.state_file),
            (ENV_HOST_TELEMETRY_FILE, &self.telemetry_file),
            (ENV_HOST_PROFILES_DIR, &self.profiles_dir),
        ]
    }

    /// Builds an isolated [`XdgPaths`] rooted at `base_dir` (useful for tests).
    #[must_use]
    pub fn under(base_dir: &Path) -> Self {
        Self {
            home_dir: base_dir.join("home"),
            config_file: base_dir.join("config").join(CONFIG_FILE_NAME),
            state_file: base_dir.join("state").join(STATE_FILE_NAME),
            telemetry_file: base_dir.join("state").join(TELEMETRY_FILE_NAME),
            profiles_dir: base_dir.join(PROFILES_DIR_NAME),
        }
    }
}

fn non_empty_env_path(var: &str) -> Option<PathBuf> {
    env::var_os(var)
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
}

fn env_path_or(var: &str, fallback: &Path) -> PathBuf {
    non_empty_env_path(var).unwrap_or_else(|| fallback.to_path_buf())
}
