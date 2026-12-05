//! Minimal stdio MCP server powering Codex CLI's `tui_extensions_statusline`.

use super::format::{StatusLineModel, account_coat_rgb};
use super::{
    SessionScope, apply_model_compaction_advice, effective_statusline_for_account, record,
    scoped_session_telemetry,
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use toly_core::{AccountConfig, AccountId, ProviderKind, QuotaWindow};
use toly_providers::AdapterRegistry;
use toly_store::{AppConfig, RuntimeState, XdgPaths};
use toly_usage::{CodexStatusLine, parse_codex_statusline};

/// Hidden command Codex runs as its MCP status line provider.
pub(crate) const CODEX_COMMAND_NAME: &str = "__statusline-codex";

/// MCP protocol version advertised to Codex CLI.
const PROTOCOL_VERSION: &str = "2025-06-18";
/// Resource URI advertised for Codex's status line polling.
const RESOURCE_URI: &str = "ui://toly-statusline/footer";
/// MCP server name in `initialize`.
const SERVER_NAME: &str = "toly-statusline";
/// MCP tool name matching `CodexStatusLine`.
const TOOL_NAME: &str = "statusline";
/// Metadata key where Codex passes the live thread/account snapshot.
const STATE_META_KEY: &str = "com.openai/codex-statusline-state";

/// JSON-RPC 2.0 standard error codes.
const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

/// Serves Codex CLI's MCP status line protocol over stdio for one account.
#[derive(Debug, clap::Args)]
pub struct CodexStatusline {
    account: AccountId,
}

impl CodexStatusline {
    /// Reads newline-delimited JSON-RPC requests from stdin until EOF.
    ///
    /// # Errors
    ///
    /// Returns an error if XDG directories cannot be resolved or stdio I/O fails.
    pub(crate) fn run(&self) -> Result<()> {
        let paths = XdgPaths::from_env().context("failed to resolve XDG directories")?;
        let stdin = io::stdin();
        let stdout = io::stdout();
        serve(
            &self.account,
            &paths,
            BufReader::new(stdin.lock()),
            stdout.lock(),
        )
    }
}

/// The MCP status line manager of a Codex account's profile.
pub(crate) fn codex_profile_line(paths: &XdgPaths, account: &AccountConfig) -> CodexStatusLine {
    let profile = AdapterRegistry
        .adapter_for(account.provider)
        .build_environment(account, &paths.profiles_dir);
    CodexStatusLine::new(&profile.profile_dir)
}

fn serve<R: BufRead, W: Write>(
    account: &AccountId,
    paths: &XdgPaths,
    reader: R,
    mut writer: W,
) -> Result<()> {
    let started_at = Utc::now();
    for line in reader.lines() {
        let line = line.context("failed to read MCP request")?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(account, paths, &line, Some(started_at)) {
            serde_json::to_writer(&mut writer, &reply).context("failed to encode MCP reply")?;
            writer.write_all(b"\n").context("failed to write newline")?;
            writer.flush().context("failed to flush MCP reply")?;
        }
    }
    Ok(())
}

fn handle_line(
    account: &AccountId,
    paths: &XdgPaths,
    line: &str,
    started_at: Option<DateTime<Utc>>,
) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => return Some(error_reply(&Value::Null, ERR_PARSE, "Parse error")),
    };
    let Some(obj) = request.as_object() else {
        return Some(error_reply(
            &Value::Null,
            ERR_INVALID_REQUEST,
            "Invalid request",
        ));
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        let id = obj.get("id").cloned().unwrap_or(Value::Null);
        return Some(error_reply(&id, ERR_INVALID_REQUEST, "Invalid request"));
    };
    let Some(id) = obj.get("id").cloned() else {
        // JSON-RPC notifications have no id and expect no reply.
        return None;
    };
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
    Some(
        match dispatch(account, paths, method, &params, started_at) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => error_reply(&id, code, message),
        },
    )
}

fn error_reply(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

fn dispatch(
    account: &AccountId,
    paths: &XdgPaths,
    method: &str,
    params: &Value,
    started_at: Option<DateTime<Utc>>,
) -> std::result::Result<Value, (i64, &'static str)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {}, "resources": {} },
            "serverInfo": {
                "name": SERVER_NAME,
                "version": env!("CARGO_PKG_VERSION"),
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": [{
                "name": TOOL_NAME,
                "title": "toly statusline",
                "description": "Show the active toly account and quota windows in the Codex footer.",
                "inputSchema": { "type": "object", "properties": {} },
                "_meta": {
                    "openai/ui": {
                        "entrypoints": [{
                            "type": "statusline",
                            "resourceUri": RESOURCE_URI
                        }]
                    }
                }
            }]
        })),
        "tools/call" => {
            if params["name"].as_str() != Some(TOOL_NAME) {
                return Err((ERR_INVALID_PARAMS, "Unknown tool name"));
            }
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": format!("The statusline resource is {RESOURCE_URI}.")
                }]
            }))
        }
        "resources/list" => Ok(json!({
            "resources": [{
                "name": "footer",
                "uri": RESOURCE_URI,
                "mimeType": "application/json"
            }]
        })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        "resources/read" => {
            if params["uri"].as_str() != Some(RESOURCE_URI) {
                return Err((ERR_INVALID_PARAMS, "Unknown resource URI"));
            }
            let state = &params["_meta"][STATE_META_KEY];
            let tree = render_and_record(account, paths, state, started_at);
            let text = serde_json::to_string(&tree)
                .map_err(|_| (ERR_INVALID_PARAMS, "Failed to serialize UI tree"))?;
            Ok(json!({
                "contents": [{
                    "uri": RESOURCE_URI,
                    "mimeType": "application/json",
                    "text": text
                }]
            }))
        }
        _ => Err((ERR_METHOD_NOT_FOUND, "Method not found")),
    }
}

fn render_and_record(
    account: &AccountId,
    paths: &XdgPaths,
    state: &Value,
    started_at: Option<DateTime<Utc>>,
) -> Value {
    let live_windows = parse_codex_statusline(state);
    let config = AppConfig::load(&paths.config_file).unwrap_or_default();
    let mut settings = effective_statusline_for_account(&config, account, ProviderKind::Codex);
    let enabled = settings.enabled_for(ProviderKind::Codex);
    if !enabled {
        return json!({
            "type": "row",
            "props": { "gap": 1, "wrap": "wrap" },
            "children": []
        });
    }
    if !live_windows.is_empty()
        && let Err(error) = record(&paths.state_file, account, live_windows.clone())
    {
        tracing::debug!(%account, %error, "codex status line quota not saved");
    }

    let windows: Vec<QuotaWindow> = if live_windows.is_empty() {
        RuntimeState::load(&paths.state_file)
            .ok()
            .and_then(|runtime| runtime.status_for(account).map(|s| s.windows.clone()))
            .unwrap_or_default()
    } else {
        live_windows
    };

    let coat = account_coat_rgb(&config, account, ProviderKind::Codex);
    let thread_id = state["thread"]["id"]
        .as_str()
        .or_else(|| state["thread"]["thread_id"].as_str())
        .filter(|id| !id.is_empty());
    let scope = SessionScope {
        session_id: thread_id,
        transcript_path: None,
        started_at,
    };
    let telemetry = config
        .accounts
        .iter()
        .find(|cfg| &cfg.id == account)
        .and_then(|cfg| scoped_session_telemetry(paths, cfg, settings, scope));
    let model_name = telemetry.as_ref().and_then(|s| s.model.as_deref());
    apply_model_compaction_advice(
        &config,
        ProviderKind::Codex,
        account,
        model_name,
        &mut settings,
    );
    let model_profile = config
        .autocompact
        .resolve_model_profile(ProviderKind::Codex, model_name);
    let model = StatusLineModel::build_with_profile(
        account,
        coat,
        &windows,
        telemetry.as_ref(),
        &model_profile,
        settings,
        Utc::now(),
    );
    build_ui_tree(&paths.home_dir, state, &model)
}

fn build_ui_tree(home_dir: &Path, state: &Value, model: &StatusLineModel) -> Value {
    let mut children: Vec<Value> = Vec::new();
    let push_sep = |children: &mut Vec<Value>| {
        if !children.is_empty() {
            children.push(colored_text("status-metadata", "·"));
        }
    };

    let model_info = &state["thread"]["model"];
    if let Some(display_name) = model_info["display_name"]
        .as_str()
        .filter(|name| !name.is_empty())
    {
        let label = match model_info["reasoning_level"]
            .as_str()
            .filter(|lvl| !lvl.is_empty())
        {
            Some(level) => format!("{display_name} ({level})"),
            None => display_name.to_owned(),
        };
        children.push(colored_text("status-model", &label));
    }

    if let Some(cwd) = state["thread"]["workspace"]["cwd"]
        .as_str()
        .filter(|cwd| !cwd.is_empty())
    {
        push_sep(&mut children);
        children.push(colored_text("status-path", &shorten_home(cwd, home_dir)));
    }

    push_sep(&mut children);
    children.extend(model.render_codex_nodes());

    json!({
        "type": "row",
        "props": { "gap": 1, "wrap": "wrap" },
        "children": children
    })
}

fn colored_text(color: &str, text: &str) -> Value {
    json!({
        "type": "text",
        "props": { "color": color },
        "children": [text]
    })
}

fn shorten_home(cwd: &str, home_dir: &Path) -> String {
    let home = home_dir.to_string_lossy();
    if let Some(rest) = cwd.strip_prefix(home.as_ref())
        && (rest.is_empty() || rest.starts_with('/'))
    {
        return format!("~{rest}");
    }
    cwd.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tempfile::TempDir;

    #[test]
    fn mcp_server_advertises_entrypoint_renders_tree_and_records_quota() {
        let dir = TempDir::new().expect("temp dir");
        let paths = XdgPaths::under(dir.path());
        let config = AppConfig {
            statusline_bridge: true,
            ..AppConfig::default()
        };
        config.save_atomic(&paths.config_file).expect("save config");
        let account: AccountId = "codex-host".parse().expect("id");

        let requests = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "resources/read",
                "params": {
                    "uri": RESOURCE_URI,
                    "_meta": {
                        STATE_META_KEY: {
                            "account": {
                                "rate_limits": [{
                                    "limit_id": "codex",
                                    "limit_name": null,
                                    "primary_limit": {
                                        "used_percent": 25.0,
                                        "window_minutes": 300,
                                        "resets_at": 1_800_000_000
                                    },
                                    "secondary_limit": {
                                        "used_percent": 10.0,
                                        "window_minutes": 10080,
                                        "resets_at": 1_800_500_000
                                    }
                                }]
                            },
                            "thread": {
                                "model": {
                                    "display_name": "GPT-6.2-Sol",
                                    "reasoning_level": "low"
                                },
                                "workspace": {
                                    "cwd": paths.home_dir.join("Projects/tayassu").to_string_lossy()
                                }
                            }
                        }
                    }
                }
            }),
        ];
        let input = requests
            .iter()
            .map(|req| serde_json::to_string(req).expect("json"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut output = Vec::new();

        serve(&account, &paths, Cursor::new(input.as_bytes()), &mut output).expect("serve");
        let lines: Vec<Value> = String::from_utf8(output)
            .expect("utf8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("reply json"))
            .collect();
        // Notification produced no reply, so 3 replies for 4 lines.
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(
            lines[1]["result"]["tools"][0]["_meta"]["openai/ui"]["entrypoints"][0]["resourceUri"],
            RESOURCE_URI
        );

        let tree_text = lines[2]["result"]["contents"][0]["text"]
            .as_str()
            .expect("tree text");
        let tree: Value = serde_json::from_str(tree_text).expect("tree json");
        assert_eq!(tree["type"], "row");
        let rendered = tree_text.to_owned();
        assert!(rendered.contains("GPT-6.2-Sol (low)"), "{rendered}");
        assert!(rendered.contains("~/Projects/tayassu"), "{rendered}");
        assert!(rendered.contains("codex-host"), "{rendered}");
        assert!(rendered.contains("5h 75% left"), "{rendered}");
        assert!(rendered.contains("week 90% left"), "{rendered}");

        let saved = RuntimeState::load(&paths.state_file).expect("saved state");
        let status = saved.status_for(&account).expect("account status");
        assert_eq!(status.windows.len(), 2);
    }

    #[test]
    fn renders_custom_style_direction_and_mascot_danger_colors() {
        use toly_store::{
            StatuslineColor, StatuslineDirection, StatuslineSettings, StatuslineStyle,
        };

        let dir = TempDir::new().expect("temp dir");
        let paths = XdgPaths::under(dir.path());
        let config = AppConfig {
            statusline: StatuslineSettings {
                enabled: true,
                direction: StatuslineDirection::Used,
                style: StatuslineStyle::Blocks,
                color: StatuslineColor::Mascot,
                ..StatuslineSettings::default()
            },
            ..AppConfig::default()
        };
        config.save_atomic(&paths.config_file).expect("save config");
        let account: AccountId = "codex-host".parse().expect("id");

        let state = json!({
            "account": {
                "rate_limits": [{
                    "limit_id": "codex",
                    "limit_name": null,
                    "primary_limit": {
                        "used_percent": 80.0,
                        "window_minutes": 300,
                        "resets_at": 1_800_000_000
                    },
                    "secondary_limit": {
                        "used_percent": 95.0,
                        "window_minutes": 10080,
                        "resets_at": 1_800_500_000
                    }
                }]
            }
        });

        let tree = render_and_record(&account, &paths, &state, None);
        let serialized = tree.to_string();
        assert!(serialized.contains("5h ████░ 80% used"), "{serialized}");
        assert!(serialized.contains("week ████▊ 95% used"), "{serialized}");
        assert!(serialized.contains("\"color\":\"yellow\""), "{serialized}");
        assert!(serialized.contains("\"color\":\"red\""), "{serialized}");

        // Disabled statusline renders an empty row.
        let disabled = AppConfig::default();
        disabled
            .save_atomic(&paths.config_file)
            .expect("save disabled config");
        let empty = render_and_record(&account, &paths, &state, None);
        assert_eq!(empty["children"].as_array().expect("children").len(), 0);
    }

    #[test]
    fn clean_codex_session_ignores_previous_rollout_telemetry() {
        let dir = TempDir::new().expect("temp dir");
        let paths = XdgPaths::under(dir.path());
        let account: AccountId = "codex-host".parse().expect("id");
        let mut config = AppConfig {
            statusline_bridge: true,
            statusline: toly_store::StatuslineSettings {
                show_telemetry: true,
                ..toly_store::StatuslineSettings::default()
            },
            ..AppConfig::default()
        };
        config.accounts.push(AccountConfig::new(
            account.clone(),
            ProviderKind::Codex,
            "Codex Host".parse().expect("label"),
        ));
        config.save_atomic(&paths.config_file).expect("save config");

        let profile = AdapterRegistry
            .adapter_for(ProviderKind::Codex)
            .build_environment(&config.accounts[0], &paths.profiles_dir);
        let sessions_dir = profile.state_root().join("sessions/2026/12/03");
        std::fs::create_dir_all(&sessions_dir).expect("mkdir");
        let old_rollout = sessions_dir.join("rollout-2026-12-03T10-00-00-old-thread.jsonl");
        std::fs::write(
            &old_rollout,
            concat!(
                r#"{"timestamp":"2026-12-03T10:00:00Z","type":"session_meta","payload":{"cli_version":"0.171.0"}}"#,
                "\n",
                r#"{"timestamp":"2026-12-03T10:05:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":500000},"last_token_usage":{"input_tokens":192000,"cached_input_tokens":190000,"output_tokens":32000},"model_context_window":480000}}}"#,
                "\n",
            ),
        )
        .expect("write rollout");

        let started_at = DateTime::parse_from_rfc3339("2026-12-03T12:00:00Z")
            .expect("ts")
            .with_timezone(&Utc);
        let state = json!({
            "thread": {
                "model": { "display_name": "GPT-6.2-Sol", "reasoning_level": "high" }
            }
        });

        let tree = render_and_record(&account, &paths, &state, Some(started_at));
        let serialized = tree.to_string();
        assert!(serialized.contains("GPT-6.2-Sol (high)"), "{serialized}");
        assert!(!serialized.contains("192k"), "{serialized}");
        assert!(!serialized.contains("! cmp"), "{serialized}");

        // Matching thread.id still resolves a resumed session.
        let resumed_state = json!({
            "thread": {
                "id": "old-thread",
                "model": { "display_name": "GPT-6.2-Sol", "reasoning_level": "high" }
            }
        });
        let resumed_tree = render_and_record(&account, &paths, &resumed_state, Some(started_at));
        let resumed_serialized = resumed_tree.to_string();
        assert!(resumed_serialized.contains("192k"), "{resumed_serialized}");
    }
}
