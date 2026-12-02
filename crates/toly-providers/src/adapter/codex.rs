//! Codex CLI.

mod dialect;
mod session;

use crate::adapter::ProviderAdapter;
use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::isolation::{ProfileEnvironment, TomlKeyMerge};
use crate::provider::{LaunchRules, Provider};
use crate::translation::ArgDialect;
use toly_core::ProviderKind;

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
    "mcp_oauth_credentials_store",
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
/// Subcommand used by Codex to resume a prior conversation.
const CODEX_RESUME_SUBCOMMAND: &str = "resume";

const CODEX_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Codex,
    native_env_var: Some(CODEX_HOME_ENV),
    extra_home_links: &[],
    mapped_links: CODEX_MAPPED_LINKS,
    json_merges: &[],
    toml_merges: &[TomlKeyMerge {
        source_rel: ".codex/config.toml",
        dest_rel: "config.toml",
        keys: CODEX_ALLOWLIST_CONFIG_KEYS,
        create_if_missing: false,
    }],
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
    fn arg_dialect(&self) -> &'static dyn ArgDialect {
        &dialect::DIALECT
    }

    fn kind(&self) -> ProviderKind {
        CODEX_SPEC.kind
    }

    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        Some(self)
    }

    fn session_catalog(&self) -> Option<&dyn crate::provider::SessionCatalog> {
        Some(self)
    }

    fn compaction_control(&self) -> Option<&dyn crate::provider::CompactionControl> {
        Some(self)
    }
}

impl crate::provider::CompactionControl for CodexAdapter {
    fn supports_external_compaction(&self) -> bool {
        true
    }

    fn trigger_compaction(
        &self,
        request: &crate::provider::CompactionRequest<'_>,
    ) -> Result<crate::provider::CompactionOutcome, crate::ProviderError> {
        let control_sock = request
            .profile
            .state_root()
            .join("app-server-control/app-server-control.sock");
        if !control_sock.exists() {
            return Ok(crate::provider::CompactionOutcome::NotSupported {
                reason: "no active Codex app-server control socket",
            });
        }
        tracing::debug!(
            session = %request.session_id,
            socket = %control_sock.display(),
            "Codex app-server socket present; awaiting thread/compact/start integration"
        );
        Ok(crate::provider::CompactionOutcome::NotSupported {
            reason: "thread/compact/start RPC requires an attached app-server client",
        })
    }
}

impl crate::provider::SessionCatalog for CodexAdapter {
    fn list_sessions(
        &self,
        query: &crate::provider::SessionQuery<'_>,
    ) -> Result<Vec<crate::provider::ProviderSession>, crate::ProviderError> {
        Ok(session::list_sessions(query))
    }
}

impl LaunchRules for CodexAdapter {
    /// `--model` belongs after the `resume` subcommand when resuming a session.
    fn model_option_index(&self, args: &[String]) -> usize {
        usize::from(
            args.first()
                .is_some_and(|arg| arg == CODEX_RESUME_SUBCOMMAND),
        )
    }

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
