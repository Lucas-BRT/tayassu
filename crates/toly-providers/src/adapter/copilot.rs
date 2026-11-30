//! Copilot CLI.

use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::adapter::{ENV_GNOME_KEYRING_CONTROL, ProbeOutput, ProviderAdapter};
use crate::error::ProviderError;
use crate::isolation::{JsonKeyMerge, ProfileEnvironment};
use crate::provider::{Provider, QuotaServer, QuotaSource, StructuredReading};
use crate::translation::ArgDialect;
use chrono::{DateTime, Utc};
use toly_core::{AccountConfig, ProviderKind};

/// Native home directory env var supported by GitHub Copilot CLI.
pub const COPILOT_HOME_ENV: &str = "COPILOT_HOME";

/// Credential/config filenames written under `COPILOT_HOME` after `copilot login`.
const COPILOT_CREDENTIAL_FILES: &[&str] = &["config.json", "hosts.json"];

/// Ambient host environment variables cleared before launching an isolated `copilot` profile.
const COPILOT_STRIPPED_ENV_VARS: &[&str] = &[
    "COPILOT_GITHUB_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    ENV_GNOME_KEYRING_CONTROL,
];

/// Profile-relative auth files cleared when initializing a brand-new `copilot` account.
const COPILOT_AUTH_PATHS: &[&str] = &["config.json", "hosts.json", GH_CONFIG_SUBDIR];

/// Mapped host-to-profile symlinks for `copilot` (`COPILOT_HOME`).
const COPILOT_MAPPED_LINKS: &[(&str, &str)] = &[
    (".copilot/skills", "skills"),
    (".copilot/instructions", "instructions"),
];

/// Env var moving the `gh` configuration, which `copilot` reads as a login fallback.
pub(in crate::adapter) const ENV_GH_CONFIG_DIR: &str = "GH_CONFIG_DIR";

/// Profile subdirectory used as the `gh` configuration directory of a `copilot` account.
pub(in crate::adapter) const GH_CONFIG_SUBDIR: &str = "gh";

/// Extra variables removed for allowlist `copilot` accounts.
const COPILOT_ALLOWLIST_REMOVED_ENV: &[&str] = &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"];

/// Mapped links only allowlist `copilot` accounts get.
const COPILOT_ALLOWLIST_MAPPED_LINKS: &[(&str, &str)] = &[
    (
        ".copilot/copilot-instructions.md",
        "copilot-instructions.md",
    ),
    (".copilot/agents", "agents"),
];

/// What `toly` cannot separate for `copilot`.
const COPILOT_LOGIN_CAVEAT: &str = "Copilot can fall back to your `gh` login, which is shared unless you use --isolate-tools (a keyring entry stays reachable even then); check the signed-in account";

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
