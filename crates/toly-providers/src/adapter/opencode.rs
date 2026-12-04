//! `OpenCode`.

mod dialect;
mod session;

use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::adapter::{ENV_GNOME_KEYRING_CONTROL, ProviderAdapter};
use crate::isolation::{JsonKeyMerge, ProfileEnvironment};
use crate::provider::{AuthFlow, CredentialTransfer, FailedRun, LaunchRules, Provider};
use crate::translation::ArgDialect;
use std::path::Path;
use toly_core::{AccountConfig, ModelBucket, ProviderKind};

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
        keys: &["mcp", "plugin", "instructions", "permission"],
        create_if_missing: true,
    }],
    seed_files: &[],
    toml_merges: &[],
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
    fn arg_dialect(&self) -> &'static dyn ArgDialect {
        &dialect::DIALECT
    }

    fn kind(&self) -> ProviderKind {
        OPENCODE_SPEC.kind
    }

    fn auth_flow(&self) -> Option<&dyn AuthFlow> {
        Some(self)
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

impl crate::provider::CompactionControl for OpencodeAdapter {
    fn supports_external_compaction(&self) -> bool {
        true
    }

    fn trigger_compaction(
        &self,
        request: &crate::provider::CompactionRequest<'_>,
    ) -> Result<crate::provider::CompactionOutcome, crate::ProviderError> {
        let Some(port) = request.profile.service_port else {
            return Ok(crate::provider::CompactionOutcome::NotSupported {
                reason: "OpenCode managed service port is not configured",
            });
        };
        let param = format!("sessionID={}", request.session_id.as_str());
        let server = format!("http://127.0.0.1:{port}");
        Ok(crate::adapter::run_cli_compaction(
            request,
            &[
                "api",
                "session.compact",
                "--param",
                &param,
                "--server",
                &server,
            ],
            "opencode session.compact",
            "OpenCode server declined session.compact or is not running",
        ))
    }
}

impl crate::provider::SessionCatalog for OpencodeAdapter {
    fn list_sessions(
        &self,
        query: &crate::provider::SessionQuery<'_>,
    ) -> Result<Vec<crate::provider::ProviderSession>, crate::ProviderError> {
        Ok(session::list_sessions(query))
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

    fn failed_model(&self, run: &FailedRun<'_>) -> Option<ModelBucket> {
        session::failed_model(run)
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

/// Derives a stable per-account managed-service port so isolated `opencode` homes never share one.
fn opencode_service_port(account_id: &str) -> u16 {
    let hash = account_id.bytes().fold(FNV_OFFSET_BASIS, |acc, byte| {
        (acc ^ u32::from(byte)).wrapping_mul(FNV_PRIME)
    });
    let offset = u16::try_from(hash % OPENCODE_SERVICE_PORT_SPAN).unwrap_or_default();
    OPENCODE_SERVICE_PORT_BASE + offset
}

#[cfg(all(test, unix))]
mod tests {
    use super::OpencodeAdapter;
    use crate::isolation::{IsolationStrategy, ProfileEnvironment};
    use crate::process::Caller;
    use crate::provider::{CompactionOutcome, CompactionRequest, Provider};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;
    use toly_core::SessionId;

    struct NoopCaller;
    impl Caller for NoopCaller {
        fn cancelled(&self) -> bool {
            false
        }

        fn notice(&self, _message: &str) {}
    }

    #[test]
    fn trigger_compaction_invokes_session_compact_on_managed_port() {
        let dir = TempDir::new().expect("tempdir");
        let args_log = dir.path().join("args.txt");
        let script = dir.path().join("fake-opencode.sh");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\n",
                args_log.display()
            ),
        )
        .expect("write");
        let mut perms = fs::metadata(&script).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).expect("chmod");

        let profile = ProfileEnvironment::new(
            dir.path().to_path_buf(),
            IsolationStrategy::FakeHome {
                shared_links: Vec::new(),
            },
        )
        .with_service_port(41_234);
        let sid = SessionId::parse("ses-open-1").expect("id");
        let outcome = OpencodeAdapter
            .compaction_control()
            .expect("compaction_control")
            .trigger_compaction(&CompactionRequest {
                executable: &script,
                profile: &profile,
                session_id: &sid,
                caller: &NoopCaller,
            })
            .expect("trigger");
        assert_eq!(outcome, CompactionOutcome::Triggered);
        let recorded = fs::read_to_string(&args_log).expect("read");
        assert_eq!(
            recorded.trim(),
            "api session.compact --param sessionID=ses-open-1 --server http://127.0.0.1:41234"
        );
    }
}
