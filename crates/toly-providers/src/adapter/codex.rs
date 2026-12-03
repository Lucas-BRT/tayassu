//! Codex CLI.

#[cfg(unix)]
mod compact;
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

    fn supports_live_socket_compaction(&self) -> bool {
        true
    }

    fn trigger_live_compaction(
        &self,
        request: &crate::provider::CompactionRequest<'_>,
    ) -> Result<crate::provider::CompactionOutcome, crate::ProviderError> {
        #[cfg(target_os = "linux")]
        crate::codex_daemon::restore_missing_link(&request.profile.profile_dir);
        #[cfg(unix)]
        {
            let control_sock = request
                .profile
                .state_root()
                .join("app-server-control/app-server-control.sock");
            if control_sock.exists() {
                return compact::compact_over_socket(
                    &control_sock,
                    request.session_id,
                    request.caller,
                );
            }
            Ok(crate::provider::CompactionOutcome::NotSupported {
                reason: "no active Codex app-server control socket",
            })
        }
        #[cfg(not(unix))]
        {
            let _ = request;
            Ok(crate::provider::CompactionOutcome::NotSupported {
                reason: "Codex app-server compaction requires Unix IPC",
            })
        }
    }

    fn trigger_compaction(
        &self,
        request: &crate::provider::CompactionRequest<'_>,
    ) -> Result<crate::provider::CompactionOutcome, crate::ProviderError> {
        #[cfg(unix)]
        {
            match self.trigger_live_compaction(request) {
                Ok(crate::provider::CompactionOutcome::Triggered) => {
                    return Ok(crate::provider::CompactionOutcome::Triggered);
                }
                Ok(other) => {
                    tracing::debug!(?other, "control socket declined compaction; trying stdio");
                }
                Err(err) => {
                    tracing::debug!(%err, "control socket compaction failed; trying stdio");
                }
            }
            if session::is_session_active(request.profile, request.session_id) {
                return Ok(crate::provider::CompactionOutcome::NotSupported {
                    reason: "Codex session is active in another process without a control socket",
                });
            }
            compact::compact_via_stdio(request)
        }
        #[cfg(not(unix))]
        {
            let _ = request;
            Ok(crate::provider::CompactionOutcome::NotSupported {
                reason: "Codex app-server compaction requires Unix IPC",
            })
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::CodexAdapter;
    use super::compact::compact_over_socket;
    use crate::isolation::{IsolationStrategy, ProfileEnvironment};
    use crate::process::Caller;
    use crate::provider::{CompactionOutcome, CompactionRequest, Provider};
    use serde_json::{Value, json};
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::thread;
    use toly_core::SessionId;

    struct NoopCaller;
    impl Caller for NoopCaller {
        fn cancelled(&self) -> bool {
            false
        }

        fn notice(&self, _message: &str) {}
    }

    #[test]
    fn socket_compaction_performs_initialize_and_thread_compact_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock_path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();

            reader.read_line(&mut line).expect("init");
            let init: Value = serde_json::from_str(&line).expect("json");
            assert_eq!(init["method"], "initialize");
            writeln!(stream, "{}", json!({"id": init["id"], "result": {}})).expect("write");
            stream.flush().expect("flush");

            line.clear();
            reader.read_line(&mut line).expect("initialized");
            let initialized: Value = serde_json::from_str(&line).expect("json");
            assert_eq!(initialized["method"], "initialized");

            line.clear();
            reader.read_line(&mut line).expect("compact");
            let req: Value = serde_json::from_str(&line).expect("json");
            assert_eq!(req["method"], "thread/compact/start");
            assert_eq!(req["params"]["threadId"], "ses-123");
            writeln!(stream, "{}", json!({"id": req["id"], "result": {}})).expect("write");
            writeln!(
                stream,
                "{}",
                json!({"method": "contextCompacted", "params": {"threadId": "ses-123", "turnId": "t-1"}})
            )
            .expect("notify");
            stream.flush().expect("flush");
        });

        let sid = SessionId::parse("ses-123").expect("id");
        let outcome = compact_over_socket(&sock_path, &sid, &NoopCaller).expect("compact");
        server.join().expect("server");
        assert_eq!(outcome, CompactionOutcome::Triggered);
    }

    #[test]
    fn socket_compaction_returns_not_supported_on_rpc_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock_path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("init");
            let init: Value = serde_json::from_str(&line).expect("json");
            writeln!(stream, "{}", json!({"id": init["id"], "result": {}})).expect("write");
            line.clear();
            reader.read_line(&mut line).expect("initialized");
            line.clear();
            reader.read_line(&mut line).expect("compact");
            let req: Value = serde_json::from_str(&line).expect("json");
            writeln!(
                stream,
                "{}",
                json!({"id": req["id"], "error": {"code": -32600, "message": "unsupported"}})
            )
            .expect("write");
            stream.flush().expect("flush");
        });

        let sid = SessionId::parse("ses-123").expect("id");
        let outcome = compact_over_socket(&sock_path, &sid, &NoopCaller).expect("compact");
        server.join().expect("server");
        assert!(matches!(outcome, CompactionOutcome::NotSupported { .. }));
    }

    #[test]
    fn trigger_compaction_skips_stdio_when_writer_lock_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let locks_dir = dir.path().join("thread-writer-locks");
        fs::create_dir_all(&locks_dir).expect("locks dir");
        fs::write(locks_dir.join("ses-active.lock"), "").expect("lock");

        let profile = ProfileEnvironment::new(
            dir.path().to_path_buf(),
            IsolationStrategy::NativeEnvVar {
                var_name: "CODEX_HOME",
            },
        );
        let sid = SessionId::parse("ses-active").expect("id");
        let adapter = CodexAdapter;
        let outcome = adapter
            .compaction_control()
            .expect("compaction_control")
            .trigger_compaction(&CompactionRequest {
                executable: Path::new("/nonexistent/codex"),
                profile: &profile,
                session_id: &sid,
                caller: &NoopCaller,
            })
            .expect("active session returns outcome instead of spawning");
        assert!(matches!(outcome, CompactionOutcome::NotSupported { .. }));
    }

    #[test]
    fn trigger_live_compaction_returns_not_supported_without_socket() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = ProfileEnvironment::new(
            dir.path().to_path_buf(),
            IsolationStrategy::NativeEnvVar {
                var_name: "CODEX_HOME",
            },
        );
        let sid = SessionId::parse("ses-live").expect("id");
        let adapter = CodexAdapter;
        assert!(
            adapter
                .compaction_control()
                .expect("control")
                .supports_live_socket_compaction()
        );
        let outcome = adapter
            .compaction_control()
            .expect("control")
            .trigger_live_compaction(&CompactionRequest {
                executable: Path::new("/nonexistent/codex"),
                profile: &profile,
                session_id: &sid,
                caller: &NoopCaller,
            })
            .expect("missing socket does not spawn");
        assert!(matches!(outcome, CompactionOutcome::NotSupported { .. }));
    }
}
