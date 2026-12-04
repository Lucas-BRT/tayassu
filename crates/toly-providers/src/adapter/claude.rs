//! Claude Code.

mod dialect;
mod session;

use crate::adapter::ProviderAdapter;
use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::isolation::JsonKeyMerge;
use crate::provider::{
    HeadlessAdapter, HeadlessCommand, HeadlessPermissionProfile, HeadlessStageSpec, LaunchRules,
    Provider,
};
use crate::translation::ArgDialect;
use toly_core::{ModelBucket, ProviderKind, StageResult};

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
            keys: &[
                "mcpServers",
                "projects",
                "hasCompletedOnboarding",
                "shiftEnterKeyBindingInstalled",
                "claudeAiMcpEverConnected",
            ],
            create_if_missing: true,
        },
        JsonKeyMerge {
            source_rel: ".claude/settings.json",
            dest_rel: "settings.json",
            keys: &[
                "mcpServers",
                "hooks",
                "permissions",
                "autoMode",
                "enabledPlugins",
                "extraKnownMarketplaces",
            ],
            create_if_missing: true,
        },
    ],
    seed_files: &[],
    toml_merges: &[],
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

/// Adapter for Claude Code CLI (`claude`).
#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeAdapter;

impl Provider for ClaudeAdapter {
    fn arg_dialect(&self) -> &'static dyn ArgDialect {
        &dialect::DIALECT
    }

    fn kind(&self) -> ProviderKind {
        CLAUDE_SPEC.kind
    }

    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        Some(self)
    }

    fn session_catalog(&self) -> Option<&dyn crate::provider::SessionCatalog> {
        Some(self)
    }

    fn headless_adapter(&self) -> Option<&dyn HeadlessAdapter> {
        Some(self)
    }
}

impl crate::provider::SessionCatalog for ClaudeAdapter {
    fn list_sessions(
        &self,
        query: &crate::provider::SessionQuery<'_>,
    ) -> Result<Vec<crate::provider::ProviderSession>, crate::ProviderError> {
        Ok(session::list_sessions(query))
    }
}

/// Minimum auto-compact token window accepted by `claude --autocompact`.
const CLAUDE_MIN_AUTOCOMPACT_TOKENS: u64 = 100_000;
/// CLI option configuring Claude Code's auto-compact token window.
const CLAUDE_AUTOCOMPACT_OPTION: &str = "--autocompact";

impl LaunchRules for ClaudeAdapter {
    fn model_for_bucket(&self, bucket: &ModelBucket) -> Option<String> {
        CLAUDE_MODEL_ALIASES
            .contains(&bucket.as_str())
            .then(|| bucket.as_str().to_owned())
    }

    fn allows_autocompact_override(
        &self,
        profile: &crate::ProfileEnvironment,
        cwd: &std::path::Path,
    ) -> bool {
        const ENV_OVERRIDES: &[&str] = &[
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
            "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
            "DISABLE_AUTO_COMPACT",
        ];
        if ENV_OVERRIDES
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return false;
        }
        let profile_settings = profile.state_root().join(".claude/settings.json");
        std::iter::once(profile_settings)
            .chain(cwd.ancestors().flat_map(|dir| {
                [
                    dir.join(".claude/settings.json"),
                    dir.join(".claude/settings.local.json"),
                ]
            }))
            .all(|path| match std::fs::read_to_string(path) {
                Ok(settings) => {
                    !settings.contains("autoCompactWindow")
                        && !ENV_OVERRIDES.iter().any(|key| settings.contains(key))
                }
                Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            })
    }

    fn autocompact_window_args(&self, existing_args: &[String], target_tokens: u64) -> Vec<String> {
        let has_explicit = existing_args.iter().any(|arg| {
            arg.strip_prefix(CLAUDE_AUTOCOMPACT_OPTION)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
        });
        if has_explicit {
            return Vec::new();
        }
        let tokens = target_tokens.max(CLAUDE_MIN_AUTOCOMPACT_TOKENS);
        vec![CLAUDE_AUTOCOMPACT_OPTION.to_owned(), tokens.to_string()]
    }
}

impl ProviderAdapter for ClaudeAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &CLAUDE_SPEC
    }
}

/// Tools disallowed in headless `toly task` stages so subagents and web tools stay disabled.
const CLAUDE_DISALLOWED_NO_NET: &str = "Agent,WebFetch,WebSearch";
const CLAUDE_DISALLOWED_NET: &str = "Agent";
const CLAUDE_READONLY_TOOLS: &str = "Read,Grep,Glob";

impl HeadlessAdapter for ClaudeAdapter {
    fn headless_command(
        &self,
        stage: &HeadlessStageSpec,
    ) -> Result<HeadlessCommand, crate::ProviderError> {
        let mut args = vec![
            "-p".to_owned(),
            stage.prompt.clone(),
            "--output-format".to_owned(),
            "json".to_owned(),
            "--json-schema".to_owned(),
            stage.schema_json.clone(),
        ];
        match stage.permission_profile {
            HeadlessPermissionProfile::ReadOnly => {
                args.extend([
                    "--permission-mode".to_owned(),
                    "plan".to_owned(),
                    "--tools".to_owned(),
                    CLAUDE_READONLY_TOOLS.to_owned(),
                ]);
            }
            HeadlessPermissionProfile::WorkspaceWrite => {
                args.extend(["--permission-mode".to_owned(), "acceptEdits".to_owned()]);
            }
        }
        let disallowed = if stage.network {
            CLAUDE_DISALLOWED_NET
        } else {
            CLAUDE_DISALLOWED_NO_NET
        };
        args.extend(["--disallowedTools".to_owned(), disallowed.to_owned()]);
        if let Some(budget) = stage.max_cost_usd {
            args.extend(["--max-budget-usd".to_owned(), format!("{budget:.2}")]);
        }
        Ok(HeadlessCommand { args })
    }

    fn parse_stage_reply(&self, stdout: &str) -> Result<StageResult, crate::ProviderError> {
        let trimmed = stdout.trim();
        if trimmed.is_empty() {
            return Err(crate::ProviderError::InvalidStageReply(
                "empty stdout".to_owned(),
            ));
        }
        let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|err| {
            crate::ProviderError::InvalidStageReply(format!("invalid JSON output: {err}"))
        })?;
        let candidate = if let Some(structured) = value.get("structured_output")
            && !structured.is_null()
        {
            structured.clone()
        } else if let Some(result_str) = value.get("result").and_then(|v| v.as_str()) {
            serde_json::from_str(result_str).map_err(|err| {
                crate::ProviderError::InvalidStageReply(format!(
                    "invalid JSON inside `result`: {err}"
                ))
            })?
        } else {
            value
        };
        let parsed: StageResult = serde_json::from_value(candidate).map_err(|err| {
            crate::ProviderError::InvalidStageReply(format!("schema mismatch: {err}"))
        })?;
        parsed
            .validate()
            .map_err(|err| crate::ProviderError::InvalidStageReply(err.to_string()))?;
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autocompact_window_args_clamps_minimum_and_respects_user_flag() {
        assert_eq!(
            ClaudeAdapter.autocompact_window_args(&[], 59_000),
            vec!["--autocompact".to_owned(), "100000".to_owned()]
        );
        assert_eq!(
            ClaudeAdapter.autocompact_window_args(&[], 220_000),
            vec!["--autocompact".to_owned(), "220000".to_owned()]
        );
        assert_eq!(
            ClaudeAdapter.autocompact_window_args(
                &["--autocompact".to_owned(), "150000".to_owned()],
                220_000
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            ClaudeAdapter.autocompact_window_args(&["--autocompact=auto".to_owned()], 220_000),
            Vec::<String>::new()
        );
    }

    #[test]
    fn headless_command_never_skips_permissions_or_persistence() {
        let cmd = ClaudeAdapter
            .headless_command(&HeadlessStageSpec {
                prompt: "do work".to_owned(),
                worktree: std::path::PathBuf::from("."),
                schema_json: "{}".to_owned(),
                schema_path: std::path::PathBuf::from("schema.json"),
                permission_profile: HeadlessPermissionProfile::ReadOnly,
                network: false,
                max_cost_usd: Some(2.5),
            })
            .expect("command");
        assert!(
            !cmd.args
                .contains(&"--dangerously-skip-permissions".to_owned())
        );
        assert!(!cmd.args.contains(&"--no-session-persistence".to_owned()));
        assert!(!cmd.args.contains(&"--ephemeral".to_owned()));
        assert!(cmd.args.contains(&"--permission-mode".to_owned()));
        assert!(cmd.args.contains(&"plan".to_owned()));
        assert!(cmd.args.contains(&"--max-budget-usd".to_owned()));
        assert!(cmd.args.contains(&"2.50".to_owned()));
    }

    #[test]
    fn parse_stage_reply_handles_wrapper_direct_and_invalid_json() {
        let wrapped = r#"{
            "type": "result",
            "structured_output": {
                "schema_version": 1,
                "status": "done",
                "summary": "Finished",
                "next_action": "verify",
                "approval_request": null,
                "handoff": {}
            }
        }"#;
        let parsed = ClaudeAdapter
            .parse_stage_reply(wrapped)
            .expect("wrapped reply");
        assert_eq!(parsed.status, toly_core::StageStatus::Done);

        assert!(ClaudeAdapter.parse_stage_reply("").is_err());
        assert!(ClaudeAdapter.parse_stage_reply("not json").is_err());
    }
}
