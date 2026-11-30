//! Antigravity CLI (`agy`).

pub(in crate::adapter) mod usage;

use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::adapter::{ENV_GNOME_KEYRING_CONTROL, ProviderAdapter};
use crate::isolation::JsonKeyMerge;
use crate::provider::{AuthFlow, HostToken, LaunchRules, Provider, QuotaSource};
use crate::translation::ArgDialect;
use toly_core::{ModelBucket, ProviderKind};

/// Timeout in seconds passed to `agy --print-timeout` during usage probes.
pub const AGY_PROBE_TIMEOUT_SECS: u64 = 15;

/// Ambient host environment variables cleared before launching an isolated `agy` profile.
const AGY_STRIPPED_ENV_VARS: &[&str] = &[
    ENV_GNOME_KEYRING_CONTROL,
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Environment overrides injected into isolated `agy` profiles so OAuth tokens stay per-profile on disk.
const AGY_EXTRA_ENV_VARS: &[(&str, &str)] = &[("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")];

/// Profile-relative auth files or directories cleared when initializing a brand-new `agy` account.
const AGY_AUTH_PATHS: &[&str] = &[
    ".local/share/keyrings",
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".gemini/antigravity-cli/antigravity-keyring-unavailable",
    ".config/antigravity/plugin-secrets.json",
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

/// Extra variables removed for allowlist `agy` accounts: Google default credentials.
const AGY_ALLOWLIST_REMOVED_ENV: &[&str] = &[
    "AGY_ADC_AUTH",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "CLOUDSDK_CONFIG",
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

/// Real-home paths where `agy` or its Google credential chain keeps a login.
const AGY_LOGIN_PATHS: &[&str] = &[
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".config/antigravity",
    ".config/gcloud",
    ".local/share/keyrings",
];

/// What `toly` cannot separate for `agy`.
const AGY_LOGIN_CAVEAT: &str = "separate Antigravity logins rely on the undocumented AGY_CLI_FORCE_FILE_TOKEN_STORAGE switch; check the account shown by agy";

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

/// Adapter for Antigravity CLI (`agy`).
#[derive(Debug, Default, Clone, Copy)]
pub struct AgyAdapter;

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
