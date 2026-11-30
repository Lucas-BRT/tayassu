//! Claude Code.

use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::adapter::{ProbeCommand, ProbeOutput, ProviderAdapter};
use crate::error::ProviderError;
use crate::isolation::JsonKeyMerge;
use crate::provider::{LaunchRules, Provider, QuotaSource};
use crate::translation::ArgDialect;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use toly_core::{AccountConfig, ModelBucket, ProviderKind, QuotaWindow};

/// Native config directory env var supported by Claude Code CLI.
pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// Ambient host environment variables cleared before launching an isolated `claude` profile.
const CLAUDE_STRIPPED_ENV_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// Profile-relative auth files cleared when initializing a brand-new `claude` account.
const CLAUDE_AUTH_PATHS: &[&str] = &[".credentials.json", ".claude.json", ANTHROPIC_CONFIG_SUBDIR];

/// Mapped host-to-profile symlinks for `claude` (`CLAUDE_CONFIG_DIR`).
const CLAUDE_MAPPED_LINKS: &[(&str, &str)] = &[
    (".claude/skills", "skills"),
    (".claude/commands", "commands"),
    (".claude/agents", "agents"),
    (".claude/plugins", "plugins"),
    (".claude/CLAUDE.md", "CLAUDE.md"),
];

/// Env var moving the Anthropic profile directory, which `CLAUDE_CONFIG_DIR` does not move.
const ENV_ANTHROPIC_CONFIG_DIR: &str = "ANTHROPIC_CONFIG_DIR";

/// Profile subdirectory used as the Anthropic profile directory.
const ANTHROPIC_CONFIG_SUBDIR: &str = "anthropic";

/// Extra variables removed for allowlist `claude` accounts: other credential sources.
const CLAUDE_ALLOWLIST_REMOVED_ENV: &[&str] = &[
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_IDENTITY_TOKEN",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// Mapped links only allowlist `claude` accounts get.
const CLAUDE_ALLOWLIST_MAPPED_LINKS: &[(&str, &str)] = &[
    (".claude/rules", "rules"),
    (".claude/output-styles", "output-styles"),
    (".claude/workflows", "workflows"),
];

/// Claude quota buckets that are also model aliases.
const CLAUDE_MODEL_ALIASES: &[&str] = &["opus", "sonnet", "haiku"];

const CLAUDE_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Claude,
    native_env_var: Some(CLAUDE_CONFIG_DIR_ENV),
    extra_home_links: &[],
    mapped_links: CLAUDE_MAPPED_LINKS,
    json_merges: &[
        JsonKeyMerge {
            source_rel: ".claude.json",
            dest_rel: ".claude.json",
            keys: &["mcpServers"],
            create_if_missing: true,
        },
        JsonKeyMerge {
            source_rel: ".claude/settings.json",
            dest_rel: "settings.json",
            keys: &["mcpServers", "hooks", "permissions", "enabledPlugins"],
            create_if_missing: true,
        },
    ],
    seed_files: &[],
    stripped_env_vars: CLAUDE_STRIPPED_ENV_VARS,
    auth_paths: CLAUDE_AUTH_PATHS,
    login_args: &["auth", "login"],
    update_args: Some(&["update"]),
    migration_files: &[
        HostMigrationSpec {
            source_rel: ".claude/.credentials.json",
            dest_rel: ".credentials.json",
            removable_on_move: true,
        },
        HostMigrationSpec {
            source_rel: ".claude/settings.json",
            dest_rel: "settings.json",
            removable_on_move: false,
        },
        HostMigrationSpec {
            source_rel: ".claude.json",
            dest_rel: ".claude.json",
            removable_on_move: true,
        },
    ],
    update_safety_note: "Uses CLAUDE_CONFIG_DIR; ~/.local/share/claude/versions and auto-updater stay untouched",
    always_requires_relogin: false,
    allowlist: AllowlistSpec {
        mapped_links: CLAUDE_ALLOWLIST_MAPPED_LINKS,
        removed_env: CLAUDE_ALLOWLIST_REMOVED_ENV,
        private_env_dirs: &[(ENV_ANTHROPIC_CONFIG_DIR, ANTHROPIC_CONFIG_SUBDIR)],
        ..AllowlistSpec::NONE
    },
};

/// Subset of JSON fields returned by `claude auth status`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeAuthStatus {
    logged_in: bool,
    #[serde(default)]
    login_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    plan_tier: Option<String>,
}

/// Adapter for Claude Code CLI (`claude`).
#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeAdapter;

impl Provider for ClaudeAdapter {
    fn arg_dialect(&self) -> Option<&'static dyn ArgDialect> {
        Some(&crate::translation::CLAUDE)
    }

    fn kind(&self) -> ProviderKind {
        CLAUDE_SPEC.kind
    }

    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        Some(self)
    }

    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        Some(self)
    }
}

impl LaunchRules for ClaudeAdapter {
    fn model_for_bucket(&self, bucket: &ModelBucket) -> Option<String> {
        CLAUDE_MODEL_ALIASES
            .contains(&bucket.as_str())
            .then(|| bucket.as_str().to_owned())
    }
}

impl ProviderAdapter for ClaudeAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &CLAUDE_SPEC
    }
}

impl QuotaSource for ClaudeAdapter {
    fn reads_usage_screen(&self) -> bool {
        true
    }

    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec!["auth".to_owned(), "status".to_owned()],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        now: DateTime<Utc>,
    ) -> Result<ProbeOutput, ProviderError> {
        let status = raw_output
            .match_indices('{')
            .find_map(|(offset, _)| {
                serde_json::Deserializer::from_str(&raw_output[offset..])
                    .into_iter::<ClaudeAuthStatus>()
                    .next()
                    .and_then(Result::ok)
            })
            .ok_or_else(|| ProviderError::ParseUsage {
                provider: ProviderKind::Claude,
                reason: "no auth status JSON found in `claude auth status` output".to_owned(),
            })?;

        if !status.logged_in || status.login_expires_at.is_some_and(|exp| exp <= now) {
            return Err(ProviderError::AuthenticationRequired {
                provider: ProviderKind::Claude,
                account_id: account.id.clone(),
            });
        }

        let window_name = status
            .plan_tier
            .as_deref()
            .filter(|tier| !tier.trim().is_empty())
            .map_or_else(
                || "auth".to_owned(),
                |tier| format!("auth:{}", tier.trim().to_ascii_lowercase()),
            );

        Ok(ProbeOutput {
            windows: vec![QuotaWindow {
                window_name,
                bucket: ModelBucket::default_bucket(),
                remaining: None,
                resets_at: status.login_expires_at,
            }],
            ..ProbeOutput::default()
        })
    }
}
