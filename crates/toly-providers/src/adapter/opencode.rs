//! `OpenCode`.

use crate::adapter::agy::usage::{slugify, split_table_columns};
use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::adapter::{ENV_GNOME_KEYRING_CONTROL, ProbeCommand, ProbeOutput, ProviderAdapter};
use crate::error::ProviderError;
use crate::isolation::{JsonKeyMerge, ProfileEnvironment};
use crate::provider::{
    AuthFlow, CredentialTransfer, LaunchRules, Provider, QuotaSource, StructuredReading,
};
use crate::translation::ArgDialect;
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;
use std::path::Path;
use toly_core::{AccountConfig, ModelBucket, ProviderKind, QuotaWindow};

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

/// Profile-relative auth files cleared when initializing a brand-new `opencode` account.
const OPENCODE_AUTH_PATHS: &[&str] = &[
    ".local/share/opencode/auth.json",
    ".local/share/opencode/opencode.db",
    ".local/share/opencode/opencode.db-wal",
    ".local/share/opencode/opencode.db-shm",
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

/// What `toly` cannot separate for `opencode`.
const OPENCODE_LOGIN_CAVEAT: &str =
    "toly cannot block the system keyring; check the connected accounts with `opencode auth list`";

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
