//! Codex CLI.

use crate::adapter::agy::usage::AGY_AUTH_REQUIRED_MARKER;
use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::adapter::{ProbeCommand, ProbeOutput, ProviderAdapter};
use crate::error::ProviderError;
use crate::isolation::ProfileEnvironment;
use crate::provider::{LaunchRules, Provider, QuotaServer, QuotaSource, StructuredReading};
use crate::translation::ArgDialect;
use chrono::{DateTime, Utc};
use toly_core::{AccountConfig, ModelBucket, ProviderKind, QuotaWindow};

/// Native home directory env var supported by `OpenAI` Codex CLI.
pub const CODEX_HOME_ENV: &str = "CODEX_HOME";

/// Ambient host environment variables cleared before launching an isolated `codex` profile.
const CODEX_STRIPPED_ENV_VARS: &[&str] = &["OPENAI_API_KEY", "CODEX_API_KEY"];

/// Profile-relative auth files cleared when initializing a brand-new `codex` account.
const CODEX_AUTH_PATHS: &[&str] = &["auth.json"];

/// Mapped host-to-profile symlinks for `codex` (`CODEX_HOME`).
const CODEX_MAPPED_LINKS: &[(&str, &str)] = &[
    (".codex/skills", "skills"),
    (".codex/AGENTS.md", "AGENTS.md"),
    (".codex/instructions.md", "instructions.md"),
];

/// Extra variables removed for allowlist `codex` accounts.
const CODEX_ALLOWLIST_REMOVED_ENV: &[&str] = &["CODEX_ACCESS_TOKEN"];

/// Top-level `codex` `config.toml` keys copied into an allowlist profile. Model providers and
/// login settings are left out because they can hold credentials or select a login.
const CODEX_ALLOWLIST_CONFIG_KEYS: &[&str] = &[
    "agents",
    "approval_policy",
    "developer_instructions",
    "features",
    "file_opener",
    "hide_agent_reasoning",
    "history",
    "instructions",
    "marketplaces",
    "mcp_servers",
    "model",
    "model_instructions_file",
    "model_reasoning_effort",
    "model_reasoning_summary",
    "model_verbosity",
    "notify",
    "personality",
    "plugins",
    "project_doc_fallback_filenames",
    "project_doc_max_bytes",
    "project_root_markers",
    "projects",
    "sandbox_mode",
    "sandbox_workspace_write",
    "show_raw_agent_reasoning",
    "skills",
    "tool_output_token_limit",
    "tui",
    "web_search",
];

/// Argument telling Codex to run without its daemon.
const CODEX_NO_DAEMON_ARG: &str = "--no-daemon";

const CODEX_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Codex,
    native_env_var: Some(CODEX_HOME_ENV),
    extra_home_links: &[],
    mapped_links: CODEX_MAPPED_LINKS,
    json_merges: &[],
    seed_files: &[(".codex/config.toml", "config.toml")],
    stripped_env_vars: CODEX_STRIPPED_ENV_VARS,
    auth_paths: CODEX_AUTH_PATHS,
    login_args: &["login"],
    update_args: None,
    migration_files: &[
        HostMigrationSpec {
            source_rel: ".codex/auth.json",
            dest_rel: "auth.json",
            removable_on_move: true,
        },
        HostMigrationSpec {
            source_rel: ".codex/config.toml",
            dest_rel: "config.toml",
            removable_on_move: false,
        },
    ],
    update_safety_note: "Uses CODEX_HOME; ~/.codex/packages/standalone binary and auto-updater stay untouched",
    always_requires_relogin: false,
    allowlist: AllowlistSpec {
        removed_env: CODEX_ALLOWLIST_REMOVED_ENV,
        seed_toml_keys: Some(CODEX_ALLOWLIST_CONFIG_KEYS),
        ..AllowlistSpec::NONE
    },
};

/// Adapter for `OpenAI` Codex CLI (`codex`).
#[derive(Debug, Default, Clone, Copy)]
pub struct CodexAdapter;

impl Provider for CodexAdapter {
    fn arg_dialect(&self) -> Option<&'static dyn ArgDialect> {
        Some(&crate::translation::CODEX)
    }

    fn kind(&self) -> ProviderKind {
        CODEX_SPEC.kind
    }

    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        Some(self)
    }

    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        Some(self)
    }
}

impl LaunchRules for CodexAdapter {
    /// Republishes the link to a running Codex daemon, which the CLI needs unless told
    /// not to use one.
    fn before_launch(&self, profile: &ProfileEnvironment, args: &[String]) {
        #[cfg(target_os = "linux")]
        if !args.iter().any(|arg| arg == CODEX_NO_DAEMON_ARG) {
            crate::codex_daemon::restore_missing_link(&profile.profile_dir);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (profile, args);
    }
}

impl ProviderAdapter for CodexAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &CODEX_SPEC
    }
}

impl QuotaSource for CodexAdapter {
    fn structured_reading(&self) -> Option<StructuredReading> {
        Some(StructuredReading::QuotaServer(QuotaServer::CodexAppServer))
    }

    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec!["login".to_owned(), "status".to_owned()],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        _now: DateTime<Utc>,
    ) -> Result<ProbeOutput, ProviderError> {
        let lowered = raw_output.to_ascii_lowercase();
        if lowered.contains("not logged in") || lowered.contains(AGY_AUTH_REQUIRED_MARKER) {
            return Err(ProviderError::AuthenticationRequired {
                provider: ProviderKind::Codex,
                account_id: account.id.clone(),
            });
        }

        if lowered
            .lines()
            .map(str::trim)
            .any(|line| line == "logged in" || line.starts_with("logged in "))
        {
            return Ok(ProbeOutput {
                windows: vec![QuotaWindow {
                    window_name: "auth".to_owned(),
                    bucket: ModelBucket::default_bucket(),
                    remaining: None,
                    resets_at: None,
                }],
                ..ProbeOutput::default()
            });
        }

        Err(ProviderError::ParseUsage {
            provider: ProviderKind::Codex,
            reason: "unrecognized `codex login status` output".to_owned(),
        })
    }
}
