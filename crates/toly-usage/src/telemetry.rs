//! Passive per-account and per-session telemetry extraction from local provider logs.
//!
//! Only numeric token, cache, context-occupancy, timing, cost, model, and timestamp
//! fields are read. Prompt, thinking, and response text are never retained.

use crate::opencode_telemetry::{collect_sessions_from_db, parse_export_bytes};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use toly_core::{
    AccountConfig, AccountTelemetrySummary, ContextOccupancy, ProviderKind,
    SessionTelemetrySummary, TokenUsage, default_model_profile,
};
use toly_providers::ProfileEnvironment;

/// Default maximum number of newest session files scanned per account.
pub const DEFAULT_MAX_TELEMETRY_SESSIONS: usize = 20;
/// Maximum size of a single session log file read into memory (64 MiB).
const MAX_SESSION_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum directory depth when walking nested session directories (e.g. Codex `YYYY/MM/DD`).
const MAX_SCAN_DEPTH: usize = 4;

/// Collects normalized token, cache, and context telemetry for one account profile.
#[must_use]
pub fn collect_account_telemetry(
    account: &AccountConfig,
    profile: &ProfileEnvironment,
    max_sessions: usize,
) -> AccountTelemetrySummary {
    let mut summary = AccountTelemetrySummary::empty(account.id.clone(), account.provider);
    if max_sessions == 0 {
        return summary;
    }

    let state_root = profile.state_root();
    let mut sessions = if account.provider == ProviderKind::Opencode {
        collect_sessions_from_db(&state_root, max_sessions)
    } else {
        let files = match account.provider {
            ProviderKind::Claude => {
                collect_newest_jsonl(&state_root.join("projects"), 2, max_sessions)
            }
            ProviderKind::Codex => {
                collect_newest_jsonl(&state_root.join("sessions"), MAX_SCAN_DEPTH, max_sessions)
            }
            ProviderKind::Agy => collect_agy_transcripts(
                &state_root.join(".gemini/antigravity-cli/brain"),
                max_sessions,
            ),
            ProviderKind::Copilot => {
                collect_copilot_events(&state_root.join("session-state"), max_sessions)
            }
            ProviderKind::Opencode => Vec::new(),
        };
        collect_file_sessions(account.provider, files)
    };

    let mut ttft_sum: u128 = 0;
    let mut ttft_count: u64 = 0;
    let mut total_cost: f64 = 0.0;
    let mut has_cost = false;

    for session in &sessions {
        summary.turns = summary.turns.saturating_add(session.turns);
        summary.usage.add_assign(&session.usage);
        if let Some(cost) = session.reported_cost_usd {
            total_cost += cost;
            has_cost = true;
        }
        if let Some(ttft) = session.avg_ttft_ms {
            ttft_sum = ttft_sum.saturating_add(u128::from(ttft));
            ttft_count = ttft_count.saturating_add(1);
        }
        if session.last_activity > summary.last_activity {
            summary.last_activity = session.last_activity;
            if session.latest_context.is_some() {
                summary.latest_context = session.latest_context;
            }
        } else if summary.latest_context.is_none() {
            summary.latest_context = session.latest_context;
        }
    }

    sessions.sort_by_key(|session| std::cmp::Reverse(session.last_activity));
    summary.sessions_scanned = sessions.len();
    summary.avg_ttft_ms = u64::try_from(ttft_sum.checked_div(u128::from(ttft_count)).unwrap_or(0))
        .ok()
        .filter(|_| ttft_count > 0);
    summary.reported_cost_usd = has_cost.then_some(total_cost);
    summary.recent_sessions = sessions;
    summary
}

fn collect_file_sessions(
    provider: ProviderKind,
    files: Vec<(String, PathBuf)>,
) -> Vec<SessionTelemetrySummary> {
    files
        .into_iter()
        .filter_map(|(session_id, path)| {
            let meta = fs::metadata(&path).ok()?;
            if meta.len() > MAX_SESSION_FILE_BYTES {
                return None;
            }
            let bytes = fs::read(&path).ok()?;
            match provider {
                ProviderKind::Claude => parse_claude_transcript_bytes(&session_id, &bytes),
                ProviderKind::Codex => parse_codex_rollout_bytes(&session_id, &bytes),
                ProviderKind::Agy => parse_agy_transcript_bytes(&session_id, &bytes),
                ProviderKind::Copilot => parse_copilot_events_bytes(&session_id, &bytes),
                ProviderKind::Opencode => None,
            }
        })
        .collect()
}

/// Maximum number of confirmed compactions retained from a single session.
const MAX_NATIVE_COMPACTIONS: usize = 16;

#[derive(Default)]
struct NativeCompactions {
    pending: bool,
    previous: Option<(String, String, ContextOccupancy)>,
}

impl NativeCompactions {
    fn record(
        &mut self,
        summary: &mut SessionTelemetrySummary,
        model: Option<&str>,
        version: Option<&str>,
        context: ContextOccupancy,
    ) {
        let (Some(model), Some(version), Some(window)) = (model, version, context.context_window)
        else {
            return;
        };
        if context.context_tokens == 0 || context.context_tokens >= window {
            return;
        }
        let previous = self
            .previous
            .replace((model.to_owned(), version.to_owned(), context));
        let comparable = previous.filter(|(old_model, old_version, old)| {
            old_model == model && old_version == version && old.context_window == Some(window)
        });
        if std::mem::take(&mut self.pending) {
            if comparable.is_none() {
                return;
            }
            if summary.native_compactions.len() == MAX_NATIVE_COMPACTIONS {
                summary.native_compactions.remove(0);
            }
            summary
                .native_compactions
                .push(toly_core::telemetry::NativeCompactionObservation {
                    model: model.to_owned(),
                    cli_version: version.to_owned(),
                    context_window: window,
                    residual_tokens: context.context_tokens,
                    turn_growth_tokens: 0,
                });
        } else if let Some((_, _, old)) = comparable
            && let Some(sample) = summary.native_compactions.last_mut()
            && sample.model == model
            && sample.cli_version == version
            && sample.context_window == window
        {
            sample.turn_growth_tokens = sample
                .turn_growth_tokens
                .max(context.context_tokens.saturating_sub(old.context_tokens));
        }
    }
}

/// Parses Claude Code project `.jsonl` transcript bytes into a session telemetry summary.
#[must_use]
pub fn parse_claude_transcript_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut summary = SessionTelemetrySummary {
        session_id: session_id.to_owned(),
        ..SessionTelemetrySummary::default()
    };
    let mut cost_sum: f64 = 0.0;
    let mut has_cost = false;
    let mut native = NativeCompactions::default();
    let mut cli_version = None;

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(version) = obj.get("version").and_then(Value::as_str) {
            cli_version = Some(version.to_owned());
        }
        if obj.get("type").and_then(Value::as_str) == Some("system")
            && obj.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
        {
            native.pending = true;
        }
        if let Some(cost) = obj.get("costUSD").and_then(Value::as_f64) {
            cost_sum += cost;
            has_cost = true;
        }
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            continue;
        };
        let Some(usage) = msg.get("usage").and_then(Value::as_object) else {
            continue;
        };

        let uncached = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let total_cache_create = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_creation = usage.get("cache_creation").and_then(Value::as_object);
        let five_min_write = cache_creation
            .and_then(|c| c.get("ephemeral_5m_input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let one_hour_write = cache_creation
            .and_then(|c| c.get("ephemeral_1h_input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let write_unknown =
            total_cache_create.saturating_sub(five_min_write.saturating_add(one_hour_write));
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let reasoning_output = usage
            .get("output_tokens_details")
            .and_then(|d| d.get("thinking_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let turn_usage = TokenUsage {
            uncached_input: uncached,
            cache_read,
            cache_write_5m: five_min_write,
            cache_write_1h: one_hour_write,
            cache_write_unknown: write_unknown,
            output,
            reasoning_output,
        };
        let model_name = msg.get("model").and_then(Value::as_str);
        if model_name == Some("<synthetic>") && turn_usage.total_input() == 0 {
            continue;
        }
        let ts = obj.get("timestamp").and_then(parse_timestamp);
        let ctx_tokens = turn_usage.total_input();
        let ctx = (ctx_tokens > 0).then_some(ContextOccupancy {
            context_tokens: ctx_tokens,
            context_window: claude_context_window(
                model_name.or(summary.model.as_deref()),
                ctx_tokens,
            ),
        });
        if let Some(context) = ctx {
            native.record(&mut summary, model_name, cli_version.as_deref(), context);
        }
        summary.record_turn(ts, turn_usage, ctx);
        if let Some(model) = model_name {
            summary.model = Some(model.to_owned());
        }
    }

    summary.reported_cost_usd = has_cost.then_some(cost_sum);
    (summary.turns > 0).then_some(summary)
}

/// Parses Codex CLI rollout `.jsonl` bytes into a session telemetry summary.
#[must_use]
pub fn parse_codex_rollout_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut summary = SessionTelemetrySummary {
        session_id: session_id.to_owned(),
        ..SessionTelemetrySummary::default()
    };
    let mut last_total_seen: Option<u64> = None;
    let mut cli_version = None;
    let mut native = NativeCompactions::default();

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kind = obj.get("type").and_then(Value::as_str);
        if kind == Some("session_meta") {
            cli_version = obj["payload"]["cli_version"].as_str().map(str::to_owned);
        }
        if kind == Some("compacted") {
            native.pending = true;
        }
        if let Some(model) = obj
            .get("payload")
            .and_then(|p| p.get("model"))
            .and_then(Value::as_str)
        {
            summary.model = Some(model.to_owned());
        }
        if obj.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let Some(payload) = obj.get("payload").and_then(Value::as_object) else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) != Some("token_count") {
            continue;
        }
        let Some(info) = payload.get("info").and_then(Value::as_object) else {
            continue;
        };

        let total_tokens_marker = info
            .get("total_token_usage")
            .and_then(|t| t.get("total_tokens"))
            .and_then(Value::as_u64);
        if total_tokens_marker.is_some() && total_tokens_marker == last_total_seen {
            continue;
        }
        last_total_seen = total_tokens_marker;

        let Some(last) = info.get("last_token_usage").and_then(Value::as_object) else {
            continue;
        };
        let input_total = last
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cached_read = last
            .get("cached_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_write_unknown = last
            .get("cache_write_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let uncached_input =
            input_total.saturating_sub(cached_read.saturating_add(cache_write_unknown));
        let output = last
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let reasoning_output = last
            .get("reasoning_output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let turn_usage = TokenUsage {
            uncached_input,
            cache_read: cached_read,
            cache_write_5m: 0,
            cache_write_1h: 0,
            cache_write_unknown,
            output,
            reasoning_output,
        };
        let window = info.get("model_context_window").and_then(Value::as_u64);
        let ts = obj.get("timestamp").and_then(parse_timestamp);
        let context = ContextOccupancy {
            context_tokens: input_total,
            context_window: window,
        };
        let model = summary.model.clone();
        native.record(
            &mut summary,
            model.as_deref(),
            cli_version.as_deref(),
            context,
        );
        summary.record_turn(ts, turn_usage, Some(context));
    }

    (summary.turns > 0).then_some(summary)
}

/// Parses `agy` `transcript.jsonl` bytes into a session telemetry summary.
#[must_use]
pub fn parse_agy_transcript_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut summary = SessionTelemetrySummary {
        session_id: session_id.to_owned(),
        ..SessionTelemetrySummary::default()
    };

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let input = obj.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
        let cache_read = obj
            .get("cache_read_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = obj
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if input == 0 && cache_read == 0 && output == 0 {
            continue;
        }
        let turn_usage = TokenUsage {
            uncached_input: input,
            cache_read,
            cache_write_5m: 0,
            cache_write_1h: 0,
            cache_write_unknown: 0,
            output,
            reasoning_output: 0,
        };
        let ts = obj.get("created_at").and_then(parse_timestamp);
        if let Some(model) = obj.get("model").and_then(Value::as_str) {
            summary.model = Some(model.to_owned());
        }
        let window =
            default_model_profile(ProviderKind::Agy, summary.model.as_deref()).context_window;
        summary.record_turn(
            ts,
            turn_usage,
            Some(ContextOccupancy {
                context_tokens: input.saturating_add(cache_read),
                context_window: Some(window),
            }),
        );
    }

    (summary.turns > 0).then_some(summary)
}

/// Parses GitHub Copilot CLI `events.jsonl` bytes into a session telemetry summary.
#[must_use]
pub fn parse_copilot_events_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut summary = SessionTelemetrySummary {
        session_id: session_id.to_owned(),
        ..SessionTelemetrySummary::default()
    };
    let mut current_window: Option<u64> = None;
    let mut ttft_sum: u128 = 0;
    let mut ttft_count: u64 = 0;

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(event_type) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(data) = obj.get("data").and_then(Value::as_object) else {
            continue;
        };

        if event_type == "model.turn_started" {
            if let Some(limit) = data
                .get("modelInfo")
                .and_then(|info| info.get("capabilities"))
                .and_then(|cap| cap.get("limits"))
                .and_then(|limits| limits.get("max_context_window_tokens"))
                .and_then(Value::as_u64)
            {
                current_window = Some(limit);
            }
            continue;
        }
        if event_type != "model.model_call_success" {
            continue;
        }

        let Some(turn_usage) = parse_copilot_turn_usage(data) else {
            continue;
        };
        if let Some(model) = data
            .get("modelCall")
            .and_then(|call| call.get("model"))
            .and_then(Value::as_str)
        {
            summary.model = Some(model.to_owned());
        }
        if let Some(ttft_ms) = data
            .get("ttftMs")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let rounded = ttft_ms.round() as u64;
            ttft_sum = ttft_sum.saturating_add(u128::from(rounded));
            ttft_count = ttft_count.saturating_add(1);
        }
        let ts = obj.get("timestamp").and_then(parse_timestamp);
        summary.record_turn(
            ts,
            turn_usage,
            Some(ContextOccupancy {
                context_tokens: turn_usage.total_input(),
                context_window: current_window,
            }),
        );
    }

    if summary.turns == 0 {
        return None;
    }
    summary.avg_ttft_ms = u64::try_from(ttft_sum.checked_div(u128::from(ttft_count)).unwrap_or(0))
        .ok()
        .filter(|_| ttft_count > 0);
    Some(summary)
}

fn parse_copilot_turn_usage(data: &serde_json::Map<String, Value>) -> Option<TokenUsage> {
    let response_usage = data.get("responseUsage").and_then(Value::as_object);
    let reasoning_output = response_usage
        .and_then(|u| u.get("completion_tokens_details"))
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    if let Some(details) = data
        .get("copilotUsage")
        .and_then(|c| c.get("token_details"))
        .and_then(Value::as_array)
        && !details.is_empty()
    {
        let mut usage = TokenUsage {
            reasoning_output,
            ..TokenUsage::default()
        };
        for item in details {
            let count = item.get("token_count").and_then(Value::as_u64).unwrap_or(0);
            match item.get("token_type").and_then(Value::as_str) {
                Some("input") => usage.uncached_input = usage.uncached_input.saturating_add(count),
                Some("cache_read") => usage.cache_read = usage.cache_read.saturating_add(count),
                Some("cache_write") => {
                    usage.cache_write_unknown = usage.cache_write_unknown.saturating_add(count);
                }
                Some("output") => usage.output = usage.output.saturating_add(count),
                _ => {}
            }
        }
        return Some(usage);
    }

    let usage = response_usage?;
    let prompt = usage
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let prompt_details = usage
        .get("prompt_tokens_details")
        .and_then(Value::as_object);
    let cache_read = prompt_details
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = prompt_details
        .and_then(|d| d.get("cache_creation_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let uncached = prompt.saturating_sub(cache_read.saturating_add(cache_write));
    let output = usage
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(TokenUsage {
        uncached_input: uncached,
        cache_read,
        cache_write_5m: 0,
        cache_write_1h: 0,
        cache_write_unknown: cache_write,
        output,
        reasoning_output,
    })
}

/// Parses `opencode export <session_id>` JSON bytes into a session telemetry summary.
#[must_use]
pub fn parse_opencode_export_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    parse_export_bytes(session_id, bytes)
}

/// Standard Claude context window size (200k tokens).
const CLAUDE_STANDARD_CONTEXT_WINDOW: u64 = 200_000;
/// Extended Claude 1M context window size.
const CLAUDE_EXTENDED_CONTEXT_WINDOW: u64 = 1_000_000;

fn claude_context_window(model: Option<&str>, context_tokens: u64) -> Option<u64> {
    if context_tokens > CLAUDE_STANDARD_CONTEXT_WINDOW || model.is_some_and(|m| m.contains("[1m]"))
    {
        return Some(CLAUDE_EXTENDED_CONTEXT_WINDOW);
    }
    if model.is_some_and(|m| m.starts_with("claude-")) {
        return Some(CLAUDE_STANDARD_CONTEXT_WINDOW);
    }
    None
}

fn parse_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_str()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn collect_newest_jsonl(dir: &Path, max_depth: usize, limit: usize) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    walk_jsonl(dir, max_depth, &mut found);
    found.sort_by_key(|item| std::cmp::Reverse(item.0));
    found
        .into_iter()
        .take(limit)
        .map(|(_, id, path)| (id, path))
        .collect()
}

fn walk_jsonl(dir: &Path, depth_left: usize, out: &mut Vec<(SystemTime, String, PathBuf)>) {
    if depth_left == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk_jsonl(&path, depth_left - 1, out);
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((modified, id, path));
        }
    }
}

fn collect_agy_transcripts(brain_dir: &Path, limit: usize) -> Vec<(String, PathBuf)> {
    collect_named_session_files(brain_dir, ".system_generated/logs/transcript.jsonl", limit)
}

fn collect_copilot_events(session_state_dir: &Path, limit: usize) -> Vec<(String, PathBuf)> {
    collect_named_session_files(session_state_dir, "events.jsonl", limit)
}

fn collect_named_session_files(
    root: &Path,
    rel_file: &str,
    limit: usize,
) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let candidate = dir.join(rel_file);
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
        {
            let id = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((modified, id, candidate));
        }
    }
    found.sort_by_key(|item| std::cmp::Reverse(item.0));
    found
        .into_iter()
        .take(limit)
        .map(|(_, id, path)| (id, path))
        .collect()
}

/// Aggregates provider-level summaries from a slice of account summaries.
#[must_use]
pub fn summarize_by_provider(
    accounts: &[AccountTelemetrySummary],
) -> BTreeMap<ProviderKind, TokenUsage> {
    let mut map: BTreeMap<ProviderKind, TokenUsage> = BTreeMap::new();
    for account in accounts {
        map.entry(account.provider)
            .or_default()
            .add_assign(&account.usage);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_transcript_with_5m_1h_and_thinking_tokens() {
        let jsonl = concat!(
            r#"{"timestamp":"2026-12-01T18:48:09.054Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":2,"cache_creation_input_tokens":27069,"cache_read_input_tokens":30397,"output_tokens":495,"output_tokens_details":{"thinking_tokens":82},"cache_creation":{"ephemeral_1h_input_tokens":27069,"ephemeral_5m_input_tokens":0}}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-01T18:49:00.000Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":10,"cache_creation_input_tokens":500,"cache_read_input_tokens":57466,"output_tokens":200,"cache_creation":{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":500}}}}"#,
            "\n"
        );
        let parsed = parse_claude_transcript_bytes("ses-1", jsonl.as_bytes()).expect("parsed");
        assert_eq!(parsed.turns, 2);
        assert_eq!(parsed.usage.uncached_input, 12);
        assert_eq!(parsed.usage.cache_read, 87_863);
        assert_eq!(parsed.usage.cache_write_1h, 27_069);
        assert_eq!(parsed.usage.cache_write_5m, 500);
        assert_eq!(parsed.usage.output, 695);
        assert_eq!(parsed.usage.reasoning_output, 82);
        assert_eq!(parsed.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(
            parsed.latest_context.and_then(|c| c.context_window),
            Some(200_000)
        );
    }

    #[test]
    fn codex_compaction_uses_the_first_nonzero_context_reading() {
        use serde_json::json;

        const WINDOW: u64 = 475_000;
        const BEFORE: u64 = 190_000;
        const RESIDUAL: u64 = 77_000;
        const GROWTH: u64 = 6_000;
        let reading = |input| {
            json!({"type":"event_msg","payload":{"type":"token_count","info":{
                "last_token_usage":{"input_tokens":input}, "model_context_window":WINDOW
            }}})
        };
        let records = [
            json!({"type":"session_meta","payload":{"cli_version":"0.172.0"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-6.2-sol"}}),
            reading(BEFORE),
            json!({"type":"compacted"}),
            reading(0),
            reading(RESIDUAL),
            reading(RESIDUAL + GROWTH),
        ];
        let transcript = records.map(|row| row.to_string()).join("\n");
        let parsed = parse_codex_rollout_bytes("session", transcript.as_bytes()).expect("parsed");
        let [sample] = parsed.native_compactions.as_slice() else {
            panic!("expected one confirmed compaction");
        };
        assert_eq!(sample.residual_tokens, RESIDUAL);
        assert_eq!(sample.turn_growth_tokens, GROWTH);
    }

    #[test]
    fn parses_codex_rollout_deduplicating_identical_total_snapshots() {
        let jsonl = concat!(
            r#"{"timestamp":"2026-12-01T19:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":28370,"cached_input_tokens":8320,"cache_write_input_tokens":0,"output_tokens":169,"reasoning_output_tokens":0,"total_tokens":28539},"last_token_usage":{"input_tokens":28370,"cached_input_tokens":8320,"cache_write_input_tokens":0,"output_tokens":169,"reasoning_output_tokens":0,"total_tokens":28539},"model_context_window":475000}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-01T19:00:01Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":28370,"cached_input_tokens":8320,"cache_write_input_tokens":0,"output_tokens":169,"reasoning_output_tokens":0,"total_tokens":28539},"last_token_usage":{"input_tokens":28370,"cached_input_tokens":8320,"cache_write_input_tokens":0,"output_tokens":169,"reasoning_output_tokens":0,"total_tokens":28539},"model_context_window":475000}}}"#,
            "\n"
        );
        let parsed = parse_codex_rollout_bytes("rollout-1", jsonl.as_bytes()).expect("parsed");
        assert_eq!(parsed.turns, 1);
        assert_eq!(parsed.usage.cache_read, 8_320);
        assert_eq!(parsed.usage.uncached_input, 20_050);
        assert_eq!(
            parsed.latest_context.and_then(|c| c.context_window),
            Some(475_000)
        );
    }

    #[test]
    fn parses_agy_and_opencode_telemetry() {
        let agy = r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-hydrogen-medium","input_tokens":21498,"cache_read_tokens":5000,"output_tokens":483,"created_at":"2026-12-02T00:23:42Z"}"#;
        let parsed_agy = parse_agy_transcript_bytes("brain-1", agy.as_bytes()).expect("agy");
        assert_eq!(parsed_agy.usage.uncached_input, 21_498);
        assert_eq!(parsed_agy.usage.cache_read, 5_000);
        assert_eq!(parsed_agy.usage.output, 483);
        assert_eq!(
            parsed_agy.latest_context.and_then(|c| c.context_window),
            Some(1_000_000)
        );

        let opencode = r#"{"messages":[{"modelID":"claude-sonnet","cost":0.015,"tokens":{"input":1722,"output":1002,"reasoning":955,"cache":{"read":119680,"write":0}},"time":{"created":1000,"firstToken":3200,"completed":5000}}]}"#;
        let parsed_oc = parse_opencode_export_bytes("ses_1", opencode.as_bytes()).expect("oc");
        assert_eq!(parsed_oc.usage.cache_read, 119_680);
        assert_eq!(parsed_oc.usage.reasoning_output, 955);
        assert_eq!(parsed_oc.avg_ttft_ms, Some(2200));
        assert_eq!(parsed_oc.reported_cost_usd, Some(0.015));
    }

    #[test]
    fn parses_copilot_events_with_ttft_reasoning_and_window() {
        let jsonl = concat!(
            r#"{"type":"model.turn_started","data":{"model":"gpt-5.4-nano","modelInfo":{"capabilities":{"limits":{"max_context_window_tokens":128000}}}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-25T02:48:30.832Z","type":"model.model_call_success","data":{"ttftMs":883.4,"modelCall":{"model":"gpt-5.4-nano"},"responseUsage":{"completion_tokens_details":{"reasoning_tokens":21}},"copilotUsage":{"token_details":[{"token_type":"input","token_count":1410},{"token_type":"cache_read","token_count":400},{"token_type":"cache_write","token_count":100},{"token_type":"output","token_count":59}]}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-25T02:49:30.000Z","type":"model.model_call_success","data":{"ttftMs":500.6,"modelCall":{"model":"gpt-5.4-nano"},"responseUsage":{"prompt_tokens":2000,"completion_tokens":40,"prompt_tokens_details":{"cached_tokens":1000,"cache_creation_tokens":200},"completion_tokens_details":{"reasoning_tokens":5}}}}"#,
            "\n"
        );
        let parsed = parse_copilot_events_bytes("cp-1", jsonl.as_bytes()).expect("copilot");
        assert_eq!(parsed.turns, 2);
        assert_eq!(parsed.model.as_deref(), Some("gpt-5.4-nano"));
        assert_eq!(parsed.usage.uncached_input, 2_210);
        assert_eq!(parsed.usage.cache_read, 1_400);
        assert_eq!(parsed.usage.cache_write_unknown, 300);
        assert_eq!(parsed.usage.output, 99);
        assert_eq!(parsed.usage.reasoning_output, 26);
        assert_eq!(parsed.avg_ttft_ms, Some(692));
        assert_eq!(
            parsed.latest_context.and_then(|c| c.context_window),
            Some(128_000)
        );
    }
}
