//! XDG configuration (`config.toml`) and atomic state persistence (`state.json`) for `toly`.

mod atomic;
pub mod config;
pub mod error;
pub mod ledger;
pub mod logs;
pub mod paths;
pub mod project;
mod refresh_interval;
pub mod state;
pub mod task;
pub mod telemetry;

pub use atomic::{FileLock, Persistable, StorageFormat, create_private_dir_all, write_atomic};
pub use config::{
    AnimationSetting, AppConfig, AutocompactSettings, CalibrationInterval, CalibrationType,
    InvalidCalibrationInterval, MIN_CALIBRATION_INTERVAL_SECS, MascotSetting, MetricAppearance,
    RefreshSettings, ResolvedAutocompact, ResolvedMetric, ResolvedTelemetryMetrics, SetupProgress,
    StatuslineColor, StatuslineDirection, StatuslineProviders, StatuslineSettings, StatuslineStyle,
    StatuslineTelemetryDetail, StatuslineTelemetryMetrics, StatuslineTelemetryStyle,
    TelemetryMetric, ThemeSetting, UpdateChannel, resolve_autocompact_mode,
    resolve_autocompact_mode_for_model,
};
pub use error::StoreError;
pub use ledger::{LedgerEntry, TELEMETRY_LEDGER_DIR_NAME, TelemetryLedger};
pub use logs::{ExternalizedLog, externalize_sanitized_log};
pub use paths::{
    APP_DIR_NAME, CONFIG_FILE_NAME, ENV_HOST_CONFIG_FILE, ENV_HOST_HOME, ENV_HOST_PROFILES_DIR,
    ENV_HOST_STATE_FILE, ENV_HOST_TELEMETRY_FILE, LEGACY_APP_DIR_NAME, PROFILES_DIR_NAME,
    STATE_FILE_NAME, TELEMETRY_FILE_NAME, XdgPaths,
};
pub use project::{PROJECT_CONFIG_FILE_NAME, ProjectConfig};
pub use refresh_interval::{InvalidRefreshInterval, RefreshInterval};
pub use state::{RuntimeState, STATE_SCHEMA_VERSION};
pub use task::{
    TASK_SPEC_VERSION, TaskCheckSpec, TaskEvent, TaskLimitsSpec, TaskPermissionProfile,
    TaskPermissionsSpec, TaskRoutingSpec, TaskSpec, TaskStore, WorktreeLock,
};
pub use telemetry::{
    AccountQuotaCheckpoint, CompactionEventRecord, ModelCalibrationSummary, ObservedModelStats,
    RecordedSessionTelemetry, TELEMETRY_SCHEMA_VERSION, TelemetryAggregateReport,
    TelemetryCaptureContext, TelemetryGroupBy, TelemetryGroupStats, TelemetryStore,
};
