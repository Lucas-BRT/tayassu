//! Provider adapters and Linux profile isolation for `toly`.

pub mod adapter;
#[cfg(target_os = "linux")]
mod codex_daemon;
pub mod error;
pub mod isolation;
pub mod migration;
pub mod mirror;
pub mod process;
mod process_scan;
pub mod provider;
mod session_util;
mod translation;

pub use adapter::{
    AdapterRegistry, AgyAdapter, AllowlistSpec, CLAUDE_CONFIG_DIR_ENV, CODEX_HOME_ENV,
    COPILOT_HOME_ENV, ClaudeAdapter, CodexAdapter, CopilotAdapter, HostMigrationSpec,
    OpencodeAdapter, ProviderAdapter, ProviderSpec,
};
pub use error::ProviderError;
pub use isolation::{
    DEFAULT_SHARED_HOME_LINKS, ENV_HOME, ENV_XDG_CACHE_HOME, ENV_XDG_CONFIG_HOME,
    ENV_XDG_DATA_HOME, ENV_XDG_STATE_HOME, FAKE_HOME_SUBDIR, IsolationStrategy, JsonKeyMerge,
    ProfileEnvironment, SharedLink, TomlKeyMerge,
};
pub use migration::{
    DiscoveredAgent, HostDiscovery, MigrationFile, MigrationMode, MigrationSummary,
};
pub use provider::{
    AuthFlow, CompactionControl, CompactionOutcome, CompactionRequest, CredentialTransfer,
    FailedRun, HeadlessAdapter, HeadlessCommand, HeadlessPermissionProfile, HeadlessStageSpec,
    HostToken, LaunchRules, Provider, ProviderSession, SessionCatalog, SessionQuery, SessionState,
};
pub use translation::{
    ArgDialect, LaunchIntent, Loss, LossKind, Translation, is_headless, model_asked_for,
    resume_arguments, resumes_conversation, translate,
};
