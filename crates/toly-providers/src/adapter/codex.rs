//! Codex CLI.

#[cfg(unix)]
mod compact;
mod dialect;
mod session;

use crate::adapter::ProviderAdapter;
use crate::adapter::spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};
use crate::isolation::{ProfileEnvironment, TomlKeyMerge};
use crate::provider::{
    HeadlessAdapter, HeadlessCommand, HeadlessPermissionProfile, HeadlessStageSpec, LaunchRules,
    Provider,
};
use crate::translation::ArgDialect;
use toly_core::{ProviderKind, StageResult};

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

    fn headless_adapter(&self) -> Option<&dyn HeadlessAdapter> {
        Some(self)
    }
}

impl HeadlessAdapter for CodexAdapter {
    fn headless_command(
        &self,
        stage: &HeadlessStageSpec,
    ) -> Result<HeadlessCommand, crate::ProviderError> {
        if stage.network {
            return Err(crate::ProviderError::UnsupportedTaskOption(
                "codex headless sandbox keeps network disabled".to_owned(),
            ));
        }
        let sandbox = match stage.permission_profile {
            HeadlessPermissionProfile::ReadOnly => "read-only",
            HeadlessPermissionProfile::WorkspaceWrite => "workspace-write",
        };
        let args = vec![
            "exec".to_owned(),
            "-s".to_owned(),
            sandbox.to_owned(),
            "-C".to_owned(),
            stage.worktree.display().to_string(),
            "--output-schema".to_owned(),
            stage.schema_path.display().to_string(),
            "--json".to_owned(),
            stage.prompt.clone(),
        ];
        Ok(HeadlessCommand { args })
    }

    fn parse_stage_reply(&self, stdout: &str) -> Result<StageResult, crate::ProviderError> {
        let trimmed = stdout.trim();
        if trimmed.is_empty() {
            return Err(crate::ProviderError::InvalidStageReply(
                "empty stdout".to_owned(),
            ));
        }
        if let Ok(direct) = serde_json::from_str::<StageResult>(trimmed) {
            direct
                .validate()
                .map_err(|err| crate::ProviderError::InvalidStageReply(err.to_string()))?;
            return Ok(direct);
        }

        for line in trimmed.lines().rev() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if let Ok(direct) = serde_json::from_value::<StageResult>(value.clone()) {
                direct
                    .validate()
                    .map_err(|err| crate::ProviderError::InvalidStageReply(err.to_string()))?;
                return Ok(direct);
            }
            if let Some(text) = value["item"]["text"]
                .as_str()
                .or_else(|| value["text"].as_str())
                && let Ok(parsed) = serde_json::from_str::<StageResult>(text)
            {
                parsed
                    .validate()
                    .map_err(|err| crate::ProviderError::InvalidStageReply(err.to_string()))?;
                return Ok(parsed);
            }
        }

        Err(crate::ProviderError::InvalidStageReply(
            "no valid StageResult JSON found in codex stdout".to_owned(),
        ))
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

/// Codex native compaction limit, in tokens.
const CODEX_AUTOCOMPACT_KEY: &str = "model_auto_compact_token_limit";

impl LaunchRules for CodexAdapter {
    fn allows_autocompact_override(
        &self,
        profile: &ProfileEnvironment,
        cwd: &std::path::Path,
    ) -> bool {
        let profile_config = profile.state_root().join("config.toml");
        std::iter::once(profile_config)
            .chain(cwd.ancestors().map(|dir| dir.join(".codex/config.toml")))
            .all(|path| match std::fs::read_to_string(path) {
                Ok(config) => !config.contains(CODEX_AUTOCOMPACT_KEY),
                Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            })
    }

    fn autocompact_profile_model(&self, profile: &ProfileEnvironment) -> Option<String> {
        let config = std::fs::read_to_string(profile.state_root().join("config.toml")).ok()?;
        let config = config.parse::<toml::Table>().ok()?;
        config.get("model")?.as_str().map(str::to_owned)
    }

    fn allows_autocompact_resume(&self, profile: &ProfileEnvironment, args: &[String]) -> bool {
        args.iter().any(|arg| arg == CODEX_NO_DAEMON_ARG)
            || !profile
                .state_root()
                .join("app-server-control/app-server-control.sock")
                .exists()
    }

    fn autocompact_window_args(&self, existing_args: &[String], target_tokens: u64) -> Vec<String> {
        if existing_args
            .iter()
            .any(|arg| arg.contains(CODEX_AUTOCOMPACT_KEY))
        {
            return Vec::new();
        }
        vec![
            "-c".to_owned(),
            format!("{CODEX_AUTOCOMPACT_KEY}={target_tokens}"),
        ]
    }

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
    use crate::provider::{
        CompactionOutcome, CompactionRequest, HeadlessAdapter, HeadlessPermissionProfile,
        HeadlessStageSpec, Provider,
    };
    use serde_json::{Value, json};
    use std::fs;
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::thread;
    use toly_core::SessionId;
    use tungstenite::{Message, WebSocket};

    struct NoopCaller;
    impl Caller for NoopCaller {
        fn cancelled(&self) -> bool {
            false
        }

        fn notice(&self, _message: &str) {}
    }

    type TestSocket = WebSocket<std::os::unix::net::UnixStream>;

    fn send_socket_json(socket: &mut TestSocket, value: &Value) {
        socket
            .send(Message::Text(value.to_string().into()))
            .expect("send");
    }

    fn read_socket_json(socket: &mut TestSocket) -> Value {
        let msg = socket.read().expect("read");
        serde_json::from_str(msg.to_text().expect("text")).expect("json")
    }

    #[test]
    fn socket_compaction_performs_initialize_and_thread_compact_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock_path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind");
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("upgrade");

            let init = read_socket_json(&mut socket);
            assert_eq!(init["method"], "initialize");
            send_socket_json(&mut socket, &json!({"id": init["id"], "result": {}}));

            let initialized = read_socket_json(&mut socket);
            assert_eq!(initialized["method"], "initialized");

            let req = read_socket_json(&mut socket);
            assert_eq!(req["method"], "thread/compact/start");
            assert_eq!(req["params"]["threadId"], "ses-123");
            send_socket_json(&mut socket, &json!({"id": req["id"], "result": {}}));
            send_socket_json(
                &mut socket,
                &json!({"method": "item/completed", "params": {"threadId": "ses-123", "item": {"type": "contextCompaction"}}}),
            );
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
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("upgrade");
            let init = read_socket_json(&mut socket);
            send_socket_json(&mut socket, &json!({"id": init["id"], "result": {}}));
            assert_eq!(read_socket_json(&mut socket)["method"], "initialized");
            let req = read_socket_json(&mut socket);
            send_socket_json(
                &mut socket,
                &json!({"id": req["id"], "error": {"code": -32600, "message": "unsupported"}}),
            );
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
    fn codex_headless_command_enforces_sandbox_and_rejects_network() {
        let cmd = CodexAdapter
            .headless_command(&HeadlessStageSpec {
                prompt: "do work".to_owned(),
                worktree: Path::new("/tmp/repo").to_path_buf(),
                schema_json: "{}".to_owned(),
                schema_path: Path::new("/tmp/schema.json").to_path_buf(),
                permission_profile: HeadlessPermissionProfile::WorkspaceWrite,
                network: false,
                max_cost_usd: None,
            })
            .expect("command");
        assert_eq!(cmd.args[0], "exec");
        assert!(!cmd.args.contains(&"--ephemeral".to_owned()));
        assert!(
            !cmd.args
                .contains(&"--dangerously-bypass-approvals-and-sandbox".to_owned())
        );
        assert!(cmd.args.contains(&"workspace-write".to_owned()));

        assert!(
            CodexAdapter
                .headless_command(&HeadlessStageSpec {
                    prompt: "net".to_owned(),
                    worktree: Path::new("/tmp/repo").to_path_buf(),
                    schema_json: "{}".to_owned(),
                    schema_path: Path::new("/tmp/schema.json").to_path_buf(),
                    permission_profile: HeadlessPermissionProfile::ReadOnly,
                    network: true,
                    max_cost_usd: None,
                })
                .is_err()
        );
    }

    #[test]
    fn codex_parse_stage_reply_reads_jsonl_agent_message_and_direct_json() {
        let jsonl = r#"{"type":"thread.started","thread_id":"t1"}
{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"{\"schema_version\":1,\"status\":\"continue\",\"summary\":\"step 1\",\"next_action\":\"step 2\",\"approval_request\":null,\"handoff\":{}}"}}"#;
        let parsed = CodexAdapter.parse_stage_reply(jsonl).expect("jsonl");
        assert_eq!(parsed.status, toly_core::StageStatus::Continue);
        assert_eq!(parsed.next_action, "step 2");

        assert!(CodexAdapter.parse_stage_reply("").is_err());
        assert!(CodexAdapter.parse_stage_reply("invalid").is_err());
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
