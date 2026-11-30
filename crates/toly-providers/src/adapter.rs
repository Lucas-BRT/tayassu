use crate::error::ProviderError;
use crate::isolation::{
    DEFAULT_SHARED_HOME_LINKS, IsolationStrategy, JsonKeyMerge, ProfileEnvironment, SharedLink,
};
use crate::provider::{
    AuthFlow, CredentialTransfer, HostToken, LaunchRules, Provider, QuotaServer, QuotaSource,
    StructuredReading,
};
use crate::translation::ArgDialect;
use chrono::{DateTime, Local, NaiveDateTime, TimeDelta, Utc};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use toly_core::{
    AGY_PROBE_COOLDOWN_REASON_PREFIX, AccountConfig, CooldownEntry, DEFAULT_FALLBACK_COOLDOWN_SECS,
    ModelBucket, ProviderKind, QuotaWindow, RemainingPercent, Sharing,
};

/// Native config directory env var supported by Claude Code CLI.
pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// Native home directory env var supported by `OpenAI` Codex CLI.
pub const CODEX_HOME_ENV: &str = "CODEX_HOME";

/// Native home directory env var supported by GitHub Copilot CLI.
pub const COPILOT_HOME_ENV: &str = "COPILOT_HOME";

/// Timeout in seconds passed to `agy --print-timeout` during usage probes.
pub const AGY_PROBE_TIMEOUT_SECS: u64 = 15;

/// Env var pointing to the desktop GNOME keyring control socket.
const ENV_GNOME_KEYRING_CONTROL: &str = "GNOME_KEYRING_CONTROL";

/// Substring markers indicating a CLI hit a rate or usage limit.
const RATE_LIMIT_MARKERS: &[&str] = &[
    "rate limit",
    "usage limit",
    "quota exceeded",
    "too many requests",
    "resource_exhausted",
    "limit reached",
];

/// Keywords near a rate-limit marker confirming an error context.
const ERROR_KEYWORDS: &[&str] = &[
    "error", "429", "limit", "exceeded", "blocked", "throttl", "quota",
];

/// Byte radius inspected around a rate-limit marker (snapped to UTF-8 char boundaries).
const MARKER_CONTEXT_BYTES: usize = 30;

/// Phrases that introduce the time to wait inside a rate-limit message.
const RETRY_ANCHORS: &[&[&str]] = &[
    &["try", "again", "in"],
    &["retry", "after"],
    &["retry", "in"],
    &["resets", "in"],
    &["reset", "in"],
    &["wait"],
];

/// HTTP status text that only counts as a rate-limit marker when it stands alone.
const HTTP_TOO_MANY_REQUESTS: &str = "429";

/// Seconds per day used when parsing textual retry-after durations.
const SECS_PER_DAY: i64 = 24 * SECS_PER_HOUR;

/// Seconds per minute used when parsing textual retry-after durations.
const SECS_PER_MINUTE: i64 = 60;

/// Seconds per hour used when parsing textual retry-after durations.
const SECS_PER_HOUR: i64 = 3600;

/// Maximum retry-after duration (7 days in seconds) accepted from unstructured CLI stderr.
const MAX_PARSED_COOLDOWN_SECS: i64 = 7 * SECS_PER_DAY;

/// Substring marker emitted by `agy` when a profile has no stored OAuth credentials.
const AGY_AUTH_REQUIRED_MARKER: &str = "authentication required";

/// Minimum number of whitespace-separated columns in an `agy /usage` quota row.
const AGY_MIN_ROW_COLUMNS: usize = 3;

/// AGY marker for a quota window that does not apply to the current account.
const AGY_DISABLED_WINDOW: &str = "disabled";

/// Expected length of a short timezone offset like `-03` or `+05`.
const SHORT_TZ_OFFSET_LEN: usize = 3;

/// Expected length of a colon-separated timezone offset like `-03:00`.
const COLON_TZ_OFFSET_LEN: usize = 6;

/// Expected length of a compact timezone offset like `-0300`.
const COMPACT_TZ_OFFSET_LEN: usize = 5;

/// Credential/config filenames written under `COPILOT_HOME` after `copilot login`.
const COPILOT_CREDENTIAL_FILES: &[&str] = &["config.json", "hosts.json"];

/// Ambient host environment variables cleared before launching an isolated `agy` profile.
const AGY_STRIPPED_ENV_VARS: &[&str] = &[
    ENV_GNOME_KEYRING_CONTROL,
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Ambient host environment variables cleared before launching an isolated `claude` profile.
const CLAUDE_STRIPPED_ENV_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// Ambient host environment variables cleared before launching an isolated `codex` profile.
const CODEX_STRIPPED_ENV_VARS: &[&str] = &["OPENAI_API_KEY", "CODEX_API_KEY"];

/// Ambient host environment variables cleared before launching an isolated `copilot` profile.
const COPILOT_STRIPPED_ENV_VARS: &[&str] = &[
    "COPILOT_GITHUB_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    ENV_GNOME_KEYRING_CONTROL,
];

/// Ambient host environment variables cleared before launching an isolated `opencode` profile.
const OPENCODE_STRIPPED_ENV_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "COPILOT_GITHUB_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    ENV_GNOME_KEYRING_CONTROL,
];

/// Ambient host environment variables cleared before launching a custom provider profile.
const CUSTOM_STRIPPED_ENV_VARS: &[&str] = &[ENV_GNOME_KEYRING_CONTROL];

/// Environment overrides injected into isolated `agy` profiles so OAuth tokens stay per-profile on disk.
const AGY_EXTRA_ENV_VARS: &[(&str, &str)] = &[("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")];

/// Profile-relative auth files or directories cleared when initializing a brand-new `agy` account.
const AGY_AUTH_PATHS: &[&str] = &[
    ".local/share/keyrings",
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".gemini/antigravity-cli/antigravity-keyring-unavailable",
    ".config/antigravity/plugin-secrets.json",
];

/// Profile-relative auth files cleared when initializing a brand-new `claude` account.
const CLAUDE_AUTH_PATHS: &[&str] = &[".credentials.json", ".claude.json", ANTHROPIC_CONFIG_SUBDIR];

/// Profile-relative auth files cleared when initializing a brand-new `codex` account.
const CODEX_AUTH_PATHS: &[&str] = &["auth.json"];

/// Profile-relative auth files cleared when initializing a brand-new `copilot` account.
const COPILOT_AUTH_PATHS: &[&str] = &["config.json", "hosts.json", GH_CONFIG_SUBDIR];

/// Profile-relative auth files cleared when initializing a brand-new `opencode` account.
const OPENCODE_AUTH_PATHS: &[&str] = &[
    ".local/share/opencode/auth.json",
    ".local/share/opencode/opencode.db",
    ".local/share/opencode/opencode.db-wal",
    ".local/share/opencode/opencode.db-shm",
];

/// Shared links added for `agy` fake `HOME` so `agy update`, skills, and MCP configs stay unified.
const AGY_EXTRA_SHARED_LINKS: &[&str] = &[
    ".local/bin",
    ".agents",
    ".gemini/antigravity-cli/skills",
    ".gemini/antigravity-cli/mcp",
    ".gemini/antigravity-cli/mcp_config.json",
    ".gemini/config/mcp_config.json",
    ".gemini/config/hooks.json",
    ".gemini/config/plugins",
    ".gemini/config/skills",
    ".gemini/GEMINI.md",
];

/// Shared links added for `opencode` fake `HOME` so `opencode upgrade`, skills, and plugins stay unified.
const OPENCODE_EXTRA_SHARED_LINKS: &[&str] = &[
    ".opencode/bin",
    ".agents",
    ".config/opencode/skills",
    ".config/opencode/plugins",
    ".config/opencode/commands",
    ".config/opencode/agent",
    ".config/opencode/AGENTS.md",
];

/// Mapped host-to-profile symlinks for `claude` (`CLAUDE_CONFIG_DIR`).
const CLAUDE_MAPPED_LINKS: &[(&str, &str)] = &[
    (".claude/skills", "skills"),
    (".claude/commands", "commands"),
    (".claude/agents", "agents"),
    (".claude/plugins", "plugins"),
    (".claude/CLAUDE.md", "CLAUDE.md"),
];

/// Mapped host-to-profile symlinks for `codex` (`CODEX_HOME`).
const CODEX_MAPPED_LINKS: &[(&str, &str)] = &[
    (".codex/skills", "skills"),
    (".codex/AGENTS.md", "AGENTS.md"),
    (".codex/instructions.md", "instructions.md"),
];

/// Mapped host-to-profile symlinks for `copilot` (`COPILOT_HOME`).
const COPILOT_MAPPED_LINKS: &[(&str, &str)] = &[
    (".copilot/skills", "skills"),
    (".copilot/instructions", "instructions"),
];

/// Env var moving the Anthropic profile directory, which `CLAUDE_CONFIG_DIR` does not move.
const ENV_ANTHROPIC_CONFIG_DIR: &str = "ANTHROPIC_CONFIG_DIR";

/// Profile subdirectory used as the Anthropic profile directory.
const ANTHROPIC_CONFIG_SUBDIR: &str = "anthropic";

/// Env var moving the `gh` configuration, which `copilot` reads as a login fallback.
const ENV_GH_CONFIG_DIR: &str = "GH_CONFIG_DIR";

/// Profile subdirectory used as the `gh` configuration directory of a `copilot` account.
const GH_CONFIG_SUBDIR: &str = "gh";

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

/// Extra variables removed for allowlist `codex` accounts.
const CODEX_ALLOWLIST_REMOVED_ENV: &[&str] = &["CODEX_ACCESS_TOKEN"];

/// Extra variables removed for allowlist `copilot` accounts.
const COPILOT_ALLOWLIST_REMOVED_ENV: &[&str] = &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"];

/// Extra variables removed for allowlist `agy` accounts: Google default credentials.
const AGY_ALLOWLIST_REMOVED_ENV: &[&str] = &[
    "AGY_ADC_AUTH",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "CLOUDSDK_CONFIG",
];

/// Extra variables removed for allowlist `opencode` accounts: host config, database and cloud
/// credential sources.
const OPENCODE_ALLOWLIST_REMOVED_ENV: &[&str] = &[
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_DB",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CONFIG_FILE",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_BEARER_TOKEN_BEDROCK",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "CLOUDSDK_CONFIG",
    "AZURE_CONFIG_DIR",
];

/// Provider-specific entries shared with allowlist `agy` accounts, on top of the tooling list.
const AGY_ALLOWLIST_HOME_LINKS: &[&str] = &[
    ".local/bin",
    ".agents",
    ".gemini/skills",
    ".gemini/antigravity-cli/skills",
    ".gemini/config/mcp_config.json",
    ".gemini/config/hooks.json",
    ".gemini/config/plugins",
    ".gemini/config/skills",
    ".gemini/GEMINI.md",
];

/// Provider-specific entries shared with allowlist `opencode` accounts, on top of the tooling
/// list.
const OPENCODE_ALLOWLIST_HOME_LINKS: &[&str] = &[
    ".opencode/bin",
    ".agents",
    ".claude/skills",
    ".config/opencode/skills",
    ".config/opencode/plugins",
    ".config/opencode/commands",
    ".config/opencode/agent",
    ".config/opencode/agents",
    ".config/opencode/AGENTS.md",
];

/// Mapped links only allowlist `claude` accounts get.
const CLAUDE_ALLOWLIST_MAPPED_LINKS: &[(&str, &str)] = &[
    (".claude/rules", "rules"),
    (".claude/output-styles", "output-styles"),
    (".claude/workflows", "workflows"),
];

/// Mapped links only allowlist `copilot` accounts get.
const COPILOT_ALLOWLIST_MAPPED_LINKS: &[(&str, &str)] = &[
    (
        ".copilot/copilot-instructions.md",
        "copilot-instructions.md",
    ),
    (".copilot/agents", "agents"),
];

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

/// Real-home paths where `agy` or its Google credential chain keeps a login.
const AGY_LOGIN_PATHS: &[&str] = &[
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".config/antigravity",
    ".config/gcloud",
    ".local/share/keyrings",
];

/// Real-home paths where `opencode` or its cloud credential chains keep a login.
const OPENCODE_LOGIN_PATHS: &[&str] = &[
    ".local/share/opencode",
    ".config/opencode/opencode.json",
    ".config/opencode/opencode.jsonc",
    ".config/gcloud",
    ".aws",
    ".azure",
    ".local/share/keyrings",
];

/// Real-home paths never shared with an allowlist `custom` account, even when declared.
const CUSTOM_LOGIN_PATHS: &[&str] = &[".local/share/keyrings"];

/// What `toly` cannot separate for `agy`.
const AGY_LOGIN_CAVEAT: &str = "separate Antigravity logins rely on the undocumented AGY_CLI_FORCE_FILE_TOKEN_STORAGE switch; check the account shown by agy";

/// What `toly` cannot separate for `copilot`.
const COPILOT_LOGIN_CAVEAT: &str = "Copilot can fall back to your `gh` login, which is shared unless you use --isolate-tools (a keyring entry stays reachable even then); check the signed-in account";

/// What `toly` cannot separate for `opencode`.
const OPENCODE_LOGIN_CAVEAT: &str =
    "toly cannot block the system keyring; check the connected accounts with `opencode auth list`";

/// What `toly` cannot separate for custom CLIs.
const CUSTOM_LOGIN_CAVEAT: &str = "only the paths given with --login-path stay separate; the system keyring, environment variables and any other path can still carry a login, so check the signed-in account";

/// Token `agy` receives from the host `gh` CLI, unless the environment already has one.
const AGY_HOST_TOKEN: HostToken = HostToken {
    variable: "GH_TOKEN",
    unless_set: &["GH_TOKEN", "GITHUB_TOKEN"],
    program: "gh",
    args: &["auth", "token"],
};

/// Quota families of `agy` paired with the model id that draws on each.
const AGY_FAMILY_MODELS: &[(&str, &str)] = &[
    ("claude", "claude-sonnet-5-5-medium"),
    ("gemini", "gemini-4-carbon-medium"),
];

/// Claude quota buckets that are also model aliases.
const CLAUDE_MODEL_ALIASES: &[&str] = &["opus", "sonnet", "haiku"];

/// Argument telling Codex to run without its daemon.
const CODEX_NO_DAEMON_ARG: &str = "--no-daemon";

/// How `opencode` credentials, which are not only files, move into a profile.
const OPENCODE_CREDENTIAL_TRANSFER: CredentialTransfer = CredentialTransfer {
    export_args: &["auth", "export"],
    import_args: &["auth", "import"],
};

/// `opencode` subcommand that takes the options of a non-interactive run.
const OPENCODE_RUN_SUBCOMMAND: &str = "run";

/// First port of the range used for per-account `opencode` managed services (host default is 49374).
const OPENCODE_SERVICE_PORT_BASE: u16 = 50_000;

/// Number of ports in the per-account `opencode` managed-service range.
const OPENCODE_SERVICE_PORT_SPAN: u32 = 10_000;

/// FNV-1a 32-bit offset basis.
const FNV_OFFSET_BASIS: u32 = 0x811c_9dc5;

/// FNV-1a 32-bit prime.
const FNV_PRIME: u32 = 0x0100_0193;

/// Declarative specification of one host file eligible for `toly import`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostMigrationSpec {
    /// Relative path under the real host `$HOME`.
    pub source_rel: &'static str,
    /// Relative destination path under [`ProfileEnvironment::state_root`].
    pub dest_rel: &'static str,
    /// Whether `toly import --move-auth` removes `source_rel` after verified copy.
    pub removable_on_move: bool,
}

/// What a [`Sharing::Allowlist`] account of one provider shares and separates, on top of the
/// provider's own settings.
#[derive(Debug, Clone, Copy)]
pub struct AllowlistSpec {
    /// Provider entries linked into a `FakeHome` profile, replacing
    /// [`ProviderSpec::extra_home_links`]. [`DEFAULT_SHARED_HOME_LINKS`] always applies.
    pub home_links: &'static [&'static str],
    /// Mapped links added to [`ProviderSpec::mapped_links`].
    pub mapped_links: &'static [(&'static str, &'static str)],
    /// Variables removed in addition to the provider's usual ones.
    pub removed_env: &'static [&'static str],
    /// Variables pointed at a subdirectory of the profile, as `(name, subdirectory)`.
    pub private_env_dirs: &'static [(&'static str, &'static str)],
    /// Real-home login locations that `shared_home_links` must not expose.
    pub login_paths: &'static [&'static str],
    /// When set, TOML seed files keep only these top-level keys.
    pub seed_toml_keys: Option<&'static [&'static str]>,
    /// What `toly` cannot separate for this provider, if anything.
    pub login_caveat: Option<&'static str>,
}

impl AllowlistSpec {
    /// A specification that adds nothing.
    const NONE: Self = Self {
        home_links: &[],
        mapped_links: &[],
        removed_env: &[],
        private_env_dirs: &[],
        login_paths: &[],
        seed_toml_keys: None,
        login_caveat: None,
    };
}

/// Static declarative metadata shared across [`ProviderAdapter`] implementations.
#[derive(Debug, Clone, Copy)]
pub struct ProviderSpec {
    /// Provider kind owned by this specification.
    pub kind: ProviderKind,
    /// Dedicated home/config env var when natively supported (`None` => `FakeHome`).
    pub native_env_var: Option<&'static str>,
    /// Extra 1:1 `FakeHome` symlinks appended to [`DEFAULT_SHARED_HOME_LINKS`].
    pub extra_home_links: &'static [&'static str],
    /// Mapped host-to-profile symlinks created under `state_root` (used by `NativeEnvVar`).
    pub mapped_links: &'static [(&'static str, &'static str)],
    /// Selective non-auth JSON merges applied during profile preparation.
    pub json_merges: &'static [JsonKeyMerge],
    /// Non-JSON config files copied once when missing in `state_root`.
    pub seed_files: &'static [(&'static str, &'static str)],
    /// Ambient host env vars stripped before launching the provider CLI.
    pub stripped_env_vars: &'static [&'static str],
    /// Auth paths under `state_root` cleared on `toly add`.
    pub auth_paths: &'static [&'static str],
    /// Arguments passed to the CLI for interactive login.
    pub login_args: &'static [&'static str],
    /// Arguments passed to the CLI for self-updating on the host, if supported.
    pub update_args: Option<&'static [&'static str]>,
    /// Host credential/config files inspected by `toly import`.
    pub migration_files: &'static [HostMigrationSpec],
    /// Human-readable note explaining how auto-updates remain safe.
    pub update_safety_note: &'static str,
    /// Whether imported accounts always require an interactive `toly login`.
    pub always_requires_relogin: bool,
    /// Behaviour of [`Sharing::Allowlist`] accounts.
    pub allowlist: AllowlistSpec,
}

impl ProviderSpec {
    /// Adds to `env` what `account` takes from the real home, according to its [`Sharing`].
    fn apply_sharing(
        &self,
        account: &AccountConfig,
        env: ProfileEnvironment,
    ) -> ProfileEnvironment {
        let allowlist = match account.sharing {
            Sharing::Legacy => AllowlistSpec::NONE,
            Sharing::Allowlist => self.allowlist,
        };
        let links = self
            .mapped_links
            .iter()
            .chain(allowlist.mapped_links)
            .map(|&(src, dst)| SharedLink::mapped(src, dst))
            .collect();
        let seed_files = self
            .seed_files
            .iter()
            .map(|&(src, dst)| SharedLink::mapped(src, dst))
            .collect();
        let private_gh = account
            .isolates_tools()
            .then_some((ENV_GH_CONFIG_DIR, GH_CONFIG_SUBDIR));
        let private_dirs: Vec<(&str, String)> = allowlist
            .private_env_dirs
            .iter()
            .copied()
            .chain(private_gh)
            .map(|(name, subdir)| (name, env.profile_dir.join(subdir).display().to_string()))
            .collect();
        let mirror = match account.sharing {
            Sharing::Legacy => account.mirror_home,
            // Everything but logins is shared, so the login location must be known.
            Sharing::Allowlist => {
                !account.isolates_tools()
                    && (account.provider != ProviderKind::Custom || !account.login_paths.is_empty())
            }
        };
        env.with_mirror(mirror)
            .with_kept_profile_entries(!account.sharing.is_legacy())
            .with_env(private_dirs)
            .with_removed_env(allowlist.removed_env.iter().copied())
            .with_extra_links(links)
            .with_json_merges(self.json_merges.to_vec())
            .with_seed_files(seed_files)
            .with_seed_toml_keys(allowlist.seed_toml_keys)
            .with_login_paths(
                allowlist
                    .login_paths
                    .iter()
                    .copied()
                    .chain(account.login_paths.iter().map(String::as_str)),
            )
    }
}

const AGY_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Agy,
    native_env_var: None,
    extra_home_links: AGY_EXTRA_SHARED_LINKS,
    mapped_links: &[],
    json_merges: &[
        JsonKeyMerge {
            source_rel: ".gemini/antigravity-cli/settings.json",
            dest_rel: ".gemini/antigravity-cli/settings.json",
            keys: &["mcpServers", "mcp"],
            create_if_missing: true,
        },
        JsonKeyMerge {
            source_rel: ".gemini/settings.json",
            dest_rel: ".gemini/settings.json",
            keys: &["mcpServers", "mcp"],
            create_if_missing: true,
        },
    ],
    seed_files: &[],
    stripped_env_vars: AGY_STRIPPED_ENV_VARS,
    auth_paths: AGY_AUTH_PATHS,
    login_args: &[],
    update_args: Some(&["update"]),
    migration_files: &[HostMigrationSpec {
        source_rel: ".gemini/antigravity-cli/settings.json",
        dest_rel: ".gemini/antigravity-cli/settings.json",
        removable_on_move: false,
    }],
    update_safety_note: "Uses fake HOME with ~/.local/bin symlinked so agy update updates the shared host binary",
    always_requires_relogin: true,
    allowlist: AllowlistSpec {
        home_links: AGY_ALLOWLIST_HOME_LINKS,
        removed_env: AGY_ALLOWLIST_REMOVED_ENV,
        login_paths: AGY_LOGIN_PATHS,
        login_caveat: Some(AGY_LOGIN_CAVEAT),
        ..AllowlistSpec::NONE
    },
};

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

const COPILOT_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Copilot,
    native_env_var: Some(COPILOT_HOME_ENV),
    extra_home_links: &[],
    mapped_links: COPILOT_MAPPED_LINKS,
    json_merges: &[JsonKeyMerge {
        source_rel: ".copilot/mcp-config.json",
        dest_rel: "mcp-config.json",
        keys: &["mcpServers"],
        create_if_missing: true,
    }],
    seed_files: &[],
    stripped_env_vars: COPILOT_STRIPPED_ENV_VARS,
    auth_paths: COPILOT_AUTH_PATHS,
    login_args: &["login"],
    update_args: Some(&["update"]),
    migration_files: &[
        HostMigrationSpec {
            source_rel: ".copilot/config.json",
            dest_rel: "config.json",
            removable_on_move: true,
        },
        HostMigrationSpec {
            source_rel: ".copilot/hosts.json",
            dest_rel: "hosts.json",
            removable_on_move: true,
        },
        HostMigrationSpec {
            source_rel: ".copilot/mcp-config.json",
            dest_rel: "mcp-config.json",
            removable_on_move: false,
        },
    ],
    update_safety_note: "Uses COPILOT_HOME; ~/.local/bin/copilot and auto-updater stay untouched",
    always_requires_relogin: false,
    allowlist: AllowlistSpec {
        mapped_links: COPILOT_ALLOWLIST_MAPPED_LINKS,
        removed_env: COPILOT_ALLOWLIST_REMOVED_ENV,
        login_caveat: Some(COPILOT_LOGIN_CAVEAT),
        ..AllowlistSpec::NONE
    },
};

const OPENCODE_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Opencode,
    native_env_var: None,
    extra_home_links: OPENCODE_EXTRA_SHARED_LINKS,
    mapped_links: &[],
    json_merges: &[JsonKeyMerge {
        source_rel: ".config/opencode/opencode.json",
        dest_rel: ".config/opencode/opencode.json",
        keys: &["mcp", "plugin", "instructions"],
        create_if_missing: true,
    }],
    seed_files: &[],
    stripped_env_vars: OPENCODE_STRIPPED_ENV_VARS,
    auth_paths: OPENCODE_AUTH_PATHS,
    login_args: &["auth", "login"],
    update_args: Some(&["upgrade"]),
    migration_files: &[
        HostMigrationSpec {
            source_rel: ".config/opencode/opencode.json",
            dest_rel: ".config/opencode/opencode.json",
            removable_on_move: false,
        },
        HostMigrationSpec {
            source_rel: ".local/share/opencode/auth.json",
            dest_rel: ".local/share/opencode/auth.json",
            removable_on_move: true,
        },
    ],
    update_safety_note: "Uses fake HOME with ~/.opencode/bin symlinked so opencode upgrade updates the shared host binary",
    always_requires_relogin: false,
    allowlist: AllowlistSpec {
        home_links: OPENCODE_ALLOWLIST_HOME_LINKS,
        removed_env: OPENCODE_ALLOWLIST_REMOVED_ENV,
        login_paths: OPENCODE_LOGIN_PATHS,
        login_caveat: Some(OPENCODE_LOGIN_CAVEAT),
        ..AllowlistSpec::NONE
    },
};

const CUSTOM_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Custom,
    native_env_var: None,
    extra_home_links: &[],
    mapped_links: &[],
    json_merges: &[],
    seed_files: &[],
    stripped_env_vars: CUSTOM_STRIPPED_ENV_VARS,
    auth_paths: &[],
    login_args: &[],
    update_args: None,
    migration_files: &[],
    update_safety_note: "Custom provider; manage updates and credentials manually",
    always_requires_relogin: true,
    allowlist: AllowlistSpec {
        login_paths: CUSTOM_LOGIN_PATHS,
        login_caveat: Some(CUSTOM_LOGIN_CAVEAT),
        ..AllowlistSpec::NONE
    },
};

/// Command arguments used to probe usage or auth status non-interactively for a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeCommand {
    /// Arguments passed to the account executable.
    pub args: Vec<String>,
}

/// Structured result produced by probing a provider's usage or auth state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeOutput {
    /// Quota or auth windows reported by the provider.
    pub windows: Vec<QuotaWindow>,
    /// Cooldown entries derived from the probe output.
    pub cooldowns: Vec<CooldownEntry>,
    /// Discovered model IDs and their shared quota buckets.
    pub model_buckets: std::collections::BTreeMap<ModelBucket, ModelBucket>,
    /// Current `OpenRouter` key budget if provided.
    pub key_budget: Option<toly_core::KeyBudget>,
    /// What else the provider reported about usage.
    pub metrics: Vec<toly_core::Metric>,
}

/// Contract implemented by each AI CLI provider adapter.
pub trait ProviderAdapter: Provider {
    /// Static metadata specification for this provider.
    fn spec(&self) -> &'static ProviderSpec;

    /// Isolation strategy used for accounts of this provider.
    fn isolation(&self, account: &AccountConfig) -> IsolationStrategy {
        if let Some(var_name) = self.spec().native_env_var {
            IsolationStrategy::NativeEnvVar { var_name }
        } else {
            let provider_links = match account.sharing {
                Sharing::Legacy => self.spec().extra_home_links,
                Sharing::Allowlist => self.spec().allowlist.home_links,
            };
            IsolationStrategy::FakeHome {
                shared_links: resolved_shared_links(account, provider_links),
            }
        }
    }

    /// Arguments passed to the CLI executable for interactive account login.
    fn login_args(&self) -> Vec<String> {
        self.spec()
            .login_args
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect()
    }

    /// Arguments passed to the CLI executable to self-update in the real host `$HOME`.
    fn update_args(&self) -> Option<Vec<String>> {
        self.spec()
            .update_args
            .map(|args| args.iter().map(|arg| (*arg).to_owned()).collect())
    }

    /// Ambient host environment variables removed before launching this provider's CLI.
    fn stripped_env_vars(&self) -> &'static [&'static str] {
        self.spec().stripped_env_vars
    }

    /// Account-aware ambient host environment variables removed before launching `account`.
    fn stripped_env_vars_for(&self, _account: &AccountConfig) -> Vec<&'static str> {
        self.stripped_env_vars().to_vec()
    }

    /// Extra environment variables injected into isolated profiles for this provider.
    fn extra_env_vars(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// Relative auth files or directories under [`ProfileEnvironment::state_root`] cleared when
    /// creating a fresh profile with `toly add`.
    fn auth_paths(&self) -> &'static [&'static str] {
        self.spec().auth_paths
    }

    /// Whether [`Self::clear_auth`] would delete anything of `profile`. A link or an
    /// empty directory in place of a login holds nothing of its own.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if an auth path cannot be inspected.
    fn holds_login(&self, profile: &ProfileEnvironment) -> Result<bool, ProviderError> {
        let state_root = profile.state_root();
        for relative in self.auth_paths() {
            let path = state_root.join(relative);
            let held = match path.symlink_metadata() {
                Ok(meta) if meta.is_dir() => {
                    fs::read_dir(&path).map(|mut entries| entries.next().is_some())
                }
                Ok(meta) => Ok(meta.is_file()),
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
                Err(err) => Err(err),
            };
            if held.map_err(|source| ProviderError::Io { path, source })? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Removes any pre-existing auth artifacts for this provider from `profile` so a newly added
    /// account always starts logged out.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if an existing auth file or directory cannot be removed.
    fn clear_auth(&self, profile: &ProfileEnvironment) -> Result<(), ProviderError> {
        let state_root = profile.state_root();
        for relative in self.auth_paths() {
            let path = state_root.join(relative);
            match path.symlink_metadata() {
                Ok(meta) if meta.file_type().is_dir() => {
                    fs::remove_dir_all(&path)
                        .map_err(|source| ProviderError::Io { path, source })?;
                }
                Ok(_) => {
                    fs::remove_file(&path).map_err(|source| ProviderError::Io { path, source })?;
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(source) => return Err(ProviderError::Io { path, source }),
            }
        }
        Ok(())
    }

    /// Builds the concrete [`ProfileEnvironment`] for `account` under `profiles_root`.
    fn build_environment(
        &self,
        account: &AccountConfig,
        profiles_root: &Path,
    ) -> ProfileEnvironment {
        let spec = self.spec();
        let profile_dir = profiles_root
            .join(self.kind().as_str())
            .join(account.id.as_str());
        spec.apply_sharing(
            account,
            ProfileEnvironment::new(profile_dir, self.isolation(account))
                .with_env(self.extra_env_vars().iter().copied())
                .with_removed_env(self.stripped_env_vars_for(account)),
        )
    }

    /// Passively inspects CLI output for rate-limit signals and builds a cooldown entry.
    fn detect_rate_limit(
        &self,
        _account: &AccountConfig,
        bucket: &ModelBucket,
        output: &str,
        now: DateTime<Utc>,
    ) -> Option<CooldownEntry> {
        let lowered = output.to_ascii_lowercase();
        let has_status_429 = mentions_status_429(&lowered);
        let has_rate_limit_marker = RATE_LIMIT_MARKERS
            .iter()
            .any(|marker| is_marker_adjacent_to_error_keyword(&lowered, marker));

        if !has_status_429 && !has_rate_limit_marker {
            return None;
        }

        let duration_secs = lowered
            .lines()
            .find_map(parse_retry_after_secs)
            .unwrap_or(DEFAULT_FALLBACK_COOLDOWN_SECS);
        let bucket = if self.kind() == ProviderKind::Agy
            && bucket == &ModelBucket::default_bucket()
            && lowered.contains("third-party quota reached")
        {
            "claude".parse().ok()?
        } else {
            bucket.clone()
        };
        Some(CooldownEntry {
            bucket,
            resets_at: now + TimeDelta::seconds(duration_secs),
            reason: format!("detected-rate-limit:{}", self.kind()),
        })
    }
}

/// Adapter for Antigravity CLI (`agy`).
#[derive(Debug, Default, Clone, Copy)]
pub struct AgyAdapter;

impl AgyAdapter {
    fn normalize_bucket(group: &str) -> Result<ModelBucket, ProviderError> {
        let lowered = group.trim().to_ascii_lowercase();
        let slug = if lowered.contains("gemini") {
            "gemini".to_owned()
        } else if lowered.contains("claude") {
            "claude".to_owned()
        } else {
            slugify(group)
        };

        slug.parse().map_err(|err| ProviderError::ParseUsage {
            provider: ProviderKind::Agy,
            reason: format!("invalid model group '{group}': {err}"),
        })
    }

    fn normalize_window_name(raw_label: &str) -> String {
        let lowered = raw_label.trim().to_ascii_lowercase();
        if lowered.contains("five hour")
            || lowered.contains("5 hour")
            || lowered.contains("5h")
            || lowered.starts_with("fhour ")
        {
            "5h".to_owned()
        } else if lowered.contains("weekly") || lowered.contains("week") {
            "weekly".to_owned()
        } else {
            lowered.replace(' ', "-")
        }
    }

    fn is_quota_row(columns: &[&str]) -> bool {
        let window_col = columns[1].to_ascii_lowercase();
        let value_col = columns[2].trim();
        value_col.contains('%')
            || value_col.eq_ignore_ascii_case(AGY_DISABLED_WINDOW)
            || window_col.contains("limit")
            || window_col.contains("remaining")
            || window_col.contains("hour")
            || window_col.contains("week")
    }

    fn parse_reset_timestamp(raw: &str) -> Result<DateTime<Utc>, ProviderError> {
        let trimmed = raw.trim();
        let normalized = normalize_offset_suffix(trimmed);

        if let Ok(dt) = DateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M %z") {
            return Ok(dt.with_timezone(&Utc));
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
            return Ok(dt.with_timezone(&Utc));
        }
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M") {
            let utc_dt = naive
                .and_local_timezone(Local)
                .earliest()
                .map_or_else(|| naive.and_utc(), |local| local.with_timezone(&Utc));
            return Ok(utc_dt);
        }

        Err(ProviderError::ParseUsage {
            provider: ProviderKind::Agy,
            reason: format!("unrecognized reset timestamp '{trimmed}'"),
        })
    }
}

impl Provider for AgyAdapter {
    fn arg_dialect(&self) -> Option<&'static dyn ArgDialect> {
        Some(&crate::translation::AGY)
    }

    fn kind(&self) -> ProviderKind {
        AGY_SPEC.kind
    }

    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        Some(self)
    }

    fn auth_flow(&self) -> Option<&dyn AuthFlow> {
        Some(self)
    }

    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        Some(self)
    }
}

impl AuthFlow for AgyAdapter {
    fn login_is_left_by_interrupting(&self) -> bool {
        true
    }

    /// `agy` uses the user's GitHub login for its tools.
    fn host_token(&self) -> Option<HostToken> {
        Some(AGY_HOST_TOKEN)
    }
}

impl LaunchRules for AgyAdapter {
    fn model_for_bucket(&self, bucket: &ModelBucket) -> Option<String> {
        AGY_FAMILY_MODELS
            .iter()
            .find(|(family, _)| bucket.as_str() == *family)
            .map(|(_, model)| (*model).to_owned())
    }
}

impl ProviderAdapter for AgyAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &AGY_SPEC
    }

    fn extra_env_vars(&self) -> &'static [(&'static str, &'static str)] {
        AGY_EXTRA_ENV_VARS
    }
}

impl QuotaSource for AgyAdapter {
    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec![
                "--print-timeout".to_owned(),
                format!("{AGY_PROBE_TIMEOUT_SECS}s"),
                "--print=/usage".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        now: DateTime<Utc>,
    ) -> Result<ProbeOutput, ProviderError> {
        if raw_output
            .to_ascii_lowercase()
            .contains(AGY_AUTH_REQUIRED_MARKER)
        {
            return Err(ProviderError::AuthenticationRequired {
                provider: ProviderKind::Agy,
                account_id: account.id.clone(),
            });
        }

        let answer = json_answer(raw_output);
        let limits = match &answer {
            Some(answer) => match agy_limits_from_json(answer)? {
                Some(limits) => limits,
                None => Self::limits_from_text(answer["response"].as_str().unwrap_or_default())?,
            },
            None => Self::limits_from_text(raw_output)?,
        };
        if limits.is_empty() {
            return Err(agy_parse_error("no quota rows found in /usage output"));
        }

        let mut output = ProbeOutput::default();
        for limit in limits {
            let Some(remaining) = limit.remaining else {
                continue;
            };
            // Agy uses the Unix epoch when the quota window has not started.
            let resets_at = limit
                .resets_at
                .filter(|reset| *reset > DateTime::<Utc>::UNIX_EPOCH);

            if remaining.is_exhausted()
                && let Some(reset_instant) = resets_at
                && reset_instant > now
            {
                output.cooldowns.push(CooldownEntry {
                    bucket: limit.bucket.clone(),
                    resets_at: reset_instant,
                    reason: format!("{AGY_PROBE_COOLDOWN_REASON_PREFIX}{}", limit.window_name),
                });
            }

            output.windows.push(QuotaWindow {
                window_name: limit.window_name,
                bucket: limit.bucket,
                remaining: Some(remaining),
                resets_at,
            });
        }

        Ok(output)
    }
}

impl AgyAdapter {
    /// The quota rows of the tab-separated or column-aligned `/usage` text.
    fn limits_from_text(text: &str) -> Result<Vec<AgyLimit>, ProviderError> {
        let mut limits = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("quota:") {
                continue;
            }

            let columns = split_table_columns(trimmed);
            if columns.len() < AGY_MIN_ROW_COLUMNS || !Self::is_quota_row(&columns) {
                continue;
            }

            let bucket = Self::normalize_bucket(columns[0])?;
            let window_name = Self::normalize_window_name(columns[1]);

            if columns[2].eq_ignore_ascii_case(AGY_DISABLED_WINDOW) {
                limits.push(AgyLimit {
                    bucket,
                    window_name,
                    remaining: None,
                    resets_at: None,
                });
                continue;
            }

            let pct_raw = columns[2].strip_suffix('%').unwrap_or(columns[2]);
            let pct_value: u8 = pct_raw.parse().map_err(|err| {
                agy_parse_error(format!(
                    "invalid percentage '{}' in line '{trimmed}': {err}",
                    columns[2]
                ))
            })?;
            let remaining = RemainingPercent::try_from(pct_value).map_err(|err| {
                agy_parse_error(format!(
                    "out-of-range percentage in line '{trimmed}': {err}"
                ))
            })?;

            let resets_at = columns
                .get(3)
                .map(|raw_ts| Self::parse_reset_timestamp(raw_ts))
                .transpose()?;

            limits.push(AgyLimit {
                bucket,
                window_name,
                remaining: Some(remaining),
                resets_at,
            });
        }
        Ok(limits)
    }
}

/// One limit of the `/usage` answer.
struct AgyLimit {
    bucket: ModelBucket,
    window_name: String,
    /// `None` for a limit that does not apply to the account.
    remaining: Option<RemainingPercent>,
    resets_at: Option<DateTime<Utc>>,
}

fn agy_parse_error(reason: impl Into<String>) -> ProviderError {
    ProviderError::ParseUsage {
        provider: ProviderKind::Agy,
        reason: reason.into(),
    }
}

/// The JSON object the output starts with; whatever follows it, such as the error
/// stream, is ignored.
fn json_answer(output: &str) -> Option<serde_json::Value> {
    serde_json::Deserializer::from_str(output.trim_start())
        .into_iter::<serde_json::Value>()
        .next()?
        .ok()
        .filter(serde_json::Value::is_object)
}

/// The typed limits of a JSON answer; `None` when it has no groups of them, which
/// leaves its text. A limit that cannot be read fails the whole answer, because leaving
/// it out could hide an exhausted one.
fn agy_limits_from_json(
    answer: &serde_json::Value,
) -> Result<Option<Vec<AgyLimit>>, ProviderError> {
    let Some(groups) = answer["command"]["data"]["groups"].as_array() else {
        return Ok(None);
    };
    let mut limits = Vec::new();
    for group in groups {
        let name = group["name"]
            .as_str()
            .ok_or_else(|| agy_parse_error("quota group without a name"))?;
        let bucket = AgyAdapter::normalize_bucket(name)?;
        let entries = group["buckets"]
            .as_array()
            .ok_or_else(|| agy_parse_error("quota group without limits"))?;
        for entry in entries {
            let window_name = entry["name"]
                .as_str()
                .map(AgyAdapter::normalize_window_name)
                .ok_or_else(|| agy_parse_error("quota limit without a name"))?;
            // A disabled limit reports itself as full, so this is checked first.
            let (remaining, resets_at) = if entry["disabled"].as_bool() == Some(true) {
                (None, None)
            } else {
                let resets_at = entry["reset_time"]
                    .as_str()
                    .filter(|time| !time.is_empty())
                    .map(AgyAdapter::parse_reset_timestamp)
                    .transpose()?;
                (
                    Some(percent_of_fraction(&entry["remaining_fraction"])?),
                    resets_at,
                )
            };
            limits.push(AgyLimit {
                bucket: bucket.clone(),
                window_name,
                remaining,
                resets_at,
            });
        }
    }
    Ok(Some(limits))
}

/// A remaining fraction as a percentage, rounded up so that a small remainder does not
/// read as exhausted.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the validated percentage fits in u8"
)]
fn percent_of_fraction(value: &serde_json::Value) -> Result<RemainingPercent, ProviderError> {
    let fraction = value
        .as_f64()
        .filter(|fraction| (0.0..=1.0).contains(fraction))
        .ok_or_else(|| agy_parse_error("invalid remaining fraction"))?;
    let percent = (fraction * f64::from(toly_core::MAX_REMAINING_PERCENT)).ceil() as u8;
    RemainingPercent::try_from(percent).map_err(|_| agy_parse_error("invalid remaining fraction"))
}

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

/// Adapter for GitHub Copilot CLI (`copilot`).
#[derive(Debug, Default, Clone, Copy)]
pub struct CopilotAdapter;

impl Provider for CopilotAdapter {
    fn arg_dialect(&self) -> Option<&'static dyn ArgDialect> {
        Some(&crate::translation::COPILOT)
    }

    fn kind(&self) -> ProviderKind {
        COPILOT_SPEC.kind
    }

    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        Some(self)
    }
}

impl ProviderAdapter for CopilotAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &COPILOT_SPEC
    }
}

impl QuotaSource for CopilotAdapter {
    fn structured_reading(&self) -> Option<StructuredReading> {
        Some(StructuredReading::QuotaServer(QuotaServer::CopilotServer))
    }

    fn probes_one_at_a_time(&self) -> bool {
        true
    }

    fn probe_local(
        &self,
        account: &AccountConfig,
        env_profile: &ProfileEnvironment,
        _now: DateTime<Utc>,
    ) -> Option<Result<ProbeOutput, ProviderError>> {
        let has_profile_cred = COPILOT_CREDENTIAL_FILES
            .iter()
            .any(|name| env_profile.profile_dir.join(name).is_file());

        if has_profile_cred {
            Some(Err(ProviderError::AuthenticationUnverified {
                account_id: account.id.clone(),
            }))
        } else {
            Some(Err(ProviderError::AuthenticationRequired {
                provider: ProviderKind::Copilot,
                account_id: account.id.clone(),
            }))
        }
    }

    fn parse_usage_output(
        &self,
        _account: &AccountConfig,
        _raw_output: &str,
        _now: DateTime<Utc>,
    ) -> Result<ProbeOutput, ProviderError> {
        // There is no status command: the local reading always answers.
        Err(ProviderError::ProbeNotImplemented {
            provider: ProviderKind::Copilot,
        })
    }
}

/// Adapter for `OpenCode` CLI (`opencode`).
#[derive(Debug, Default, Clone, Copy)]
pub struct OpencodeAdapter;

impl Provider for OpencodeAdapter {
    fn arg_dialect(&self) -> Option<&'static dyn ArgDialect> {
        Some(&crate::translation::OPENCODE)
    }

    fn kind(&self) -> ProviderKind {
        OPENCODE_SPEC.kind
    }

    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        Some(self)
    }

    fn auth_flow(&self) -> Option<&dyn AuthFlow> {
        Some(self)
    }

    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        Some(self)
    }
}

impl AuthFlow for OpencodeAdapter {
    fn credential_transfer(&self) -> Option<CredentialTransfer> {
        Some(OPENCODE_CREDENTIAL_TRANSFER)
    }
}

impl LaunchRules for OpencodeAdapter {
    /// Every `OpenCode` bucket is a model id.
    fn model_for_bucket(&self, bucket: &ModelBucket) -> Option<String> {
        Some(bucket.as_str().to_owned())
    }

    /// The option belongs after the `run` subcommand.
    fn model_option_index(&self, args: &[String]) -> usize {
        usize::from(
            args.first()
                .is_some_and(|arg| arg == OPENCODE_RUN_SUBCOMMAND),
        )
    }

    fn host_configuration_name(&self) -> Option<&'static str> {
        Some("OpenCode")
    }
}

impl ProviderAdapter for OpencodeAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &OPENCODE_SPEC
    }

    fn build_environment(
        &self,
        account: &AccountConfig,
        profiles_root: &Path,
    ) -> ProfileEnvironment {
        let spec = self.spec();
        let profile_dir = profiles_root
            .join(self.kind().as_str())
            .join(account.id.as_str());
        spec.apply_sharing(
            account,
            ProfileEnvironment::new(profile_dir, self.isolation(account))
                .with_removed_env(self.stripped_env_vars_for(account)),
        )
        .with_service_port(opencode_service_port(account.id.as_str()))
    }
}

impl QuotaSource for OpencodeAdapter {
    fn structured_reading(&self) -> Option<StructuredReading> {
        Some(StructuredReading::ModelCatalog)
    }

    fn failed_status_may_ask_for_login(&self) -> bool {
        false
    }

    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec!["auth".to_owned(), "list".to_owned()],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        _now: DateTime<Utc>,
    ) -> Result<ProbeOutput, ProviderError> {
        let mut windows = Vec::new();
        let mut seen_buckets = BTreeSet::new();

        for line in raw_output.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let columns = split_table_columns(trimmed);
            let is_stored = columns
                .last()
                .is_some_and(|col| col.eq_ignore_ascii_case("stored"));
            if !is_stored {
                continue;
            }
            let raw_provider = columns[0];
            let slug = slugify(raw_provider);
            if let Ok(bucket) = slug.parse::<ModelBucket>()
                && seen_buckets.insert(bucket.clone())
            {
                windows.push(QuotaWindow {
                    window_name: "auth".to_owned(),
                    bucket,
                    remaining: None,
                    resets_at: None,
                });
            }
        }

        if windows.is_empty() {
            return Err(ProviderError::AuthenticationRequired {
                provider: ProviderKind::Opencode,
                account_id: account.id.clone(),
            });
        }

        Ok(ProbeOutput {
            windows,
            ..ProbeOutput::default()
        })
    }
}

/// Derives a stable per-account managed-service port so isolated `opencode` homes never share one.
fn opencode_service_port(account_id: &str) -> u16 {
    let hash = account_id.bytes().fold(FNV_OFFSET_BASIS, |acc, byte| {
        (acc ^ u32::from(byte)).wrapping_mul(FNV_PRIME)
    });
    let offset = u16::try_from(hash % OPENCODE_SERVICE_PORT_SPAN).unwrap_or_default();
    OPENCODE_SERVICE_PORT_BASE + offset
}

/// Generic adapter for custom subscription-authenticated CLIs.
#[derive(Debug, Default, Clone, Copy)]
pub struct CustomAdapter;

impl Provider for CustomAdapter {
    fn kind(&self) -> ProviderKind {
        CUSTOM_SPEC.kind
    }
}

impl ProviderAdapter for CustomAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &CUSTOM_SPEC
    }
}

/// Registry resolving a [`ProviderKind`] to its concrete [`ProviderAdapter`].
#[derive(Debug, Default, Clone, Copy)]
pub struct AdapterRegistry;

impl AdapterRegistry {
    /// Returns the adapter responsible for `kind`.
    #[must_use]
    pub fn adapter_for(self, kind: ProviderKind) -> Box<dyn ProviderAdapter> {
        match kind {
            ProviderKind::Agy => Box::new(AgyAdapter),
            ProviderKind::Claude => Box::new(ClaudeAdapter),
            ProviderKind::Codex => Box::new(CodexAdapter),
            ProviderKind::Copilot => Box::new(CopilotAdapter),
            ProviderKind::Opencode => Box::new(OpencodeAdapter),
            ProviderKind::Custom => Box::new(CustomAdapter),
        }
    }
}

/// Combines default shared home links, provider-specific links, and user-configured links without
/// dropping defaults when `account.shared_home_links` is populated.
fn resolved_shared_links(account: &AccountConfig, extra_defaults: &[&str]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let tooling = if account.isolates_tools() {
        &[]
    } else {
        DEFAULT_SHARED_HOME_LINKS
    };
    for entry in tooling
        .iter()
        .chain(extra_defaults.iter())
        .copied()
        .chain(account.shared_home_links.iter().map(String::as_str))
    {
        let trimmed = entry.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn slugify(raw: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            result.push(ch);
            prev_dash = false;
        } else if !prev_dash && !result.is_empty() {
            result.push('-');
            prev_dash = true;
        }
    }
    result.trim_end_matches('-').to_owned()
}

/// Splits a whitespace-aligned table row on runs of two or more ASCII spaces.
fn split_table_columns(line: &str) -> Vec<&str> {
    if line.contains('\t') {
        return line
            .split('\t')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .collect();
    }

    let mut columns = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0;
    let mut idx = 0;

    while idx < bytes.len() {
        if bytes[idx] == b' ' && idx + 1 < bytes.len() && bytes[idx + 1] == b' ' {
            let segment = line[start..idx].trim();
            if !segment.is_empty() {
                columns.push(segment);
            }
            while idx < bytes.len() && bytes[idx] == b' ' {
                idx += 1;
            }
            start = idx;
        } else {
            idx += 1;
        }
    }

    let tail = line[start..].trim();
    if !tail.is_empty() {
        columns.push(tail);
    }
    columns
}

/// Expands short timezone offsets (`-03`, `+05`) into `+HHMM` / `-HHMM` for `chrono`.
fn normalize_offset_suffix(raw: &str) -> String {
    let Some((prefix, tz)) = raw.rsplit_once(' ') else {
        return raw.to_owned();
    };
    let tz_bytes = tz.as_bytes();
    if tz_bytes.len() == SHORT_TZ_OFFSET_LEN
        && matches!(tz_bytes[0], b'+' | b'-')
        && tz_bytes[1].is_ascii_digit()
        && tz_bytes[2].is_ascii_digit()
    {
        return format!("{prefix} {tz}00");
    }
    if tz_bytes.len() == COLON_TZ_OFFSET_LEN
        && matches!(tz_bytes[0], b'+' | b'-')
        && tz_bytes[3] == b':'
    {
        let compact: String = tz.chars().filter(|&ch| ch != ':').collect();
        if compact.len() == COMPACT_TZ_OFFSET_LEN {
            return format!("{prefix} {compact}");
        }
    }
    raw.to_owned()
}

/// Extracts an approximate cooldown duration in seconds from rate-limit stderr messages
/// such as `"try again in 45 minutes"`, `"resets in 2h 30m"`, or `"retry-after: 120s"`.
fn parse_retry_after_secs(lowered: &str) -> Option<i64> {
    let normalized = lowered.replace("retry-after", "retry after");
    let tokens: Vec<&str> = normalized
        .split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '+' | '.'))
        .map(|token| token.trim_end_matches('.'))
        .filter(|token| !token.is_empty())
        .collect();

    let mut candidate_anchors: Vec<(usize, &[&str])> = Vec::new();
    for &anchor in RETRY_ANCHORS {
        for (pos, window) in tokens.windows(anchor.len()).enumerate() {
            if window == anchor {
                candidate_anchors.push((pos + anchor.len(), anchor));
            }
        }
    }
    candidate_anchors.sort_by_key(|&(start, _)| start);

    for (start, anchor) in candidate_anchors {
        if let Some(secs) = parse_duration_from_tokens(&tokens, start, anchor) {
            return Some(secs);
        }
    }
    None
}

fn parse_duration_from_tokens(tokens: &[&str], start: usize, anchor: &[&str]) -> Option<i64> {
    let mut total_secs: i64 = 0;
    let mut idx = start;
    while idx < tokens.len() {
        let token = tokens[idx];
        if let Some(secs) = parse_compact_duration_token(token) {
            total_secs = total_secs.saturating_add(secs);
            idx += 1;
        } else if let Ok(value) = token.parse::<i64>()
            && value > 0
        {
            let multiplier = tokens.get(idx + 1).copied().and_then(unit_multiplier_secs);
            match multiplier {
                Some(multiplier) => {
                    total_secs = total_secs.saturating_add(value.saturating_mul(multiplier));
                    idx += 2;
                }
                None if idx == start
                    && anchor == ["retry", "after"]
                    && tokens.get(idx + 1).is_none() =>
                {
                    total_secs = value;
                    break;
                }
                None => break,
            }
        } else if total_secs > 0 && token == "and" {
            idx += 1;
        } else {
            break;
        }
    }

    (total_secs > 0 && total_secs <= MAX_PARSED_COOLDOWN_SECS).then_some(total_secs)
}

/// Returns `true` when `text` mentions HTTP status 429 as a standalone number.
fn mentions_status_429(text: &str) -> bool {
    text.match_indices(HTTP_TOO_MANY_REQUESTS)
        .any(|(pos, found)| {
            let before = text[..pos].chars().next_back();
            let after = text[pos + found.len()..].chars().next();
            !before.is_some_and(|ch| ch.is_ascii_alphanumeric())
                && !after.is_some_and(|ch| ch.is_ascii_alphanumeric())
        })
}

/// Returns `true` when any occurrence of `marker` in `lowered` appears near an error keyword,
/// snapping slice bounds to valid UTF-8 character boundaries.
fn is_marker_adjacent_to_error_keyword(lowered: &str, marker: &str) -> bool {
    lowered.match_indices(marker).any(|(marker_pos, _)| {
        let mut start = marker_pos.saturating_sub(MARKER_CONTEXT_BYTES);
        while start > 0 && !lowered.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = std::cmp::min(
            lowered.len(),
            marker_pos + marker.len() + MARKER_CONTEXT_BYTES,
        );
        while end < lowered.len() && !lowered.is_char_boundary(end) {
            end += 1;
        }
        let window = &lowered[start..end];
        ERROR_KEYWORDS.iter().any(|kw| window.contains(*kw))
    })
}

fn parse_compact_duration_token(token: &str) -> Option<i64> {
    let mut remaining = token.strip_prefix('+').unwrap_or(token);
    let mut total: i64 = 0;
    while !remaining.is_empty() {
        let unit_start = remaining.find(|ch: char| !ch.is_ascii_digit())?;
        let (digits, suffix) = remaining.split_at(unit_start);
        let value: i64 = digits.parse().ok()?;
        let multiplier = match suffix.as_bytes().first()? {
            b'h' => SECS_PER_HOUR,
            b'm' => SECS_PER_MINUTE,
            b's' => 1,
            b'd' => SECS_PER_DAY,
            _ => return None,
        };
        total = total.saturating_add(value.saturating_mul(multiplier));
        remaining = &suffix[1..];
    }
    (total > 0).then_some(total)
}

fn unit_multiplier_secs(unit: &str) -> Option<i64> {
    match unit {
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(SECS_PER_HOUR),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(SECS_PER_MINUTE),
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        "d" | "day" | "days" => Some(SECS_PER_DAY),
        _ => None,
    }
}
