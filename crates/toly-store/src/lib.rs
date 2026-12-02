//! XDG configuration (`config.toml`) and atomic state persistence (`state.json`) for `toly`.

mod atomic;
pub mod config;
pub mod error;
pub mod logs;
pub mod paths;
pub mod project;
mod refresh_interval;
pub mod state;

pub use atomic::{FileLock, Persistable, StorageFormat, create_private_dir_all, write_atomic};
pub use config::{
    AnimationSetting, AppConfig, AutocompactSettings, MascotSetting, RefreshSettings,
    ResolvedAutocompact, SetupProgress, StatuslineColor, StatuslineDirection, StatuslineProviders,
    StatuslineSettings, StatuslineStyle, StatuslineTelemetryDetail, StatuslineTelemetryStyle,
    ThemeSetting, resolve_autocompact_mode,
};
pub use error::StoreError;
pub use logs::{ExternalizedLog, externalize_sanitized_log};
pub use paths::{
    APP_DIR_NAME, CONFIG_FILE_NAME, ENV_HOST_CONFIG_FILE, ENV_HOST_HOME, ENV_HOST_PROFILES_DIR,
    ENV_HOST_STATE_FILE, LEGACY_APP_DIR_NAME, PROFILES_DIR_NAME, STATE_FILE_NAME, XdgPaths,
};
pub use project::{PROJECT_CONFIG_FILE_NAME, ProjectConfig};
pub use refresh_interval::{InvalidRefreshInterval, RefreshInterval};
pub use state::{RuntimeState, STATE_SCHEMA_VERSION};
