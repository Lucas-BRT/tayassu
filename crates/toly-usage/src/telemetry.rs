//! Passive per-account and per-session telemetry extraction from local provider logs.
//!
//! Only numeric token, cache, context-occupancy, timing, cost, model, and timestamp
//! fields are read. Prompt, thinking, and response text are never retained.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use toly_core::{
    AccountConfig, AccountTelemetrySummary, ContextOccupancy, ProviderKind,
    SessionTelemetrySummary, TokenUsage,
};
use toly_providers::ProfileEnvironment;

/// Default maximum number of newest session files scanned per account.
pub const DEFAULT_MAX_TELEMETRY_SESSIONS: usize = 20;
/// Maximum size of a single session log file read into memory (32 MiB).
const MAX_SESSION_FILE_BYTES: u64 = 32 * 1024 * 1024;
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
    let files = match account.provider {
        ProviderKind::Claude => collect_newest_jsonl(&state_root.join("projects"), 2, max_sessions),
        ProviderKind::Codex => {
            collect_newest_jsonl(&state_root.join("sessions"), MAX_SCAN_DEPTH, max_sessions)
        }
        ProviderKind::Agy => collect_agy_transcripts(
            &state_root.join(".gemini/antigravity-cli/brain"),
            max_sessions,
        ),
        ProviderKind::Copilot | ProviderKind::Opencode => Vec::new(),
    };

    let mut sessions = Vec::new();
    let mut ttft_sum: u128 = 0;
    let mut ttft_count: u64 = 0;
    let mut total_cost: f64 = 0.0;
    let mut has_cost = false;

    for (session_id, path) in files {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_SESSION_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let parsed = match account.provider {
            ProviderKind::Claude => parse_claude_transcript_bytes(&session_id, &bytes),
            ProviderKind::Codex => parse_codex_rollout_bytes(&session_id, &bytes),
            ProviderKind::Agy => parse_agy_transcript_bytes(&session_id, &bytes),
            ProviderKind::Copilot | ProviderKind::Opencode => None,
        };
        if let Some(session) = parsed {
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
            sessions.push(session);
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

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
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
        summary.record_turn(ts, turn_usage, ctx);
        if let Some(model) = model_name {
            summary.model = Some(model.to_owned());
        }
    }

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

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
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
        summary.record_turn(
            ts,
            turn_usage,
            Some(ContextOccupancy {
                context_tokens: input_total,
                context_window: window,
            }),
        );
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
        summary.record_turn(
            ts,
            turn_usage,
            Some(ContextOccupancy {
                context_tokens: input.saturating_add(cache_read),
                context_window: None,
            }),
        );
        if let Some(model) = obj.get("model").and_then(Value::as_str) {
            summary.model = Some(model.to_owned());
        }
    }

    (summary.turns > 0).then_some(summary)
}

/// Parses `opencode export <session_id>` JSON bytes into a session telemetry summary.
#[must_use]
pub fn parse_opencode_export_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let root = serde_json::from_slice::<Value>(bytes).ok()?;
    let messages = root.get("messages").and_then(Value::as_array)?;
    let mut summary = SessionTelemetrySummary {
        session_id: session_id.to_owned(),
        ..SessionTelemetrySummary::default()
    };
    let mut ttft_sum: u128 = 0;
    let mut ttft_count: u64 = 0;
    let mut cost_sum: f64 = 0.0;
    let mut has_cost = false;

    for msg in messages {
        let Some(tokens) = msg.get("tokens").and_then(Value::as_object) else {
            continue;
        };
        let input = tokens.get("input").and_then(Value::as_u64).unwrap_or(0);
        let output = tokens.get("output").and_then(Value::as_u64).unwrap_or(0);
        let reasoning = tokens.get("reasoning").and_then(Value::as_u64).unwrap_or(0);
        let cache = tokens.get("cache").and_then(Value::as_object);
        let cache_read = cache
            .and_then(|c| c.get("read"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_write = cache
            .and_then(|c| c.get("write"))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let turn_usage = TokenUsage {
            uncached_input: input,
            cache_read,
            cache_write_5m: 0,
            cache_write_1h: 0,
            cache_write_unknown: cache_write,
            output,
            reasoning_output: reasoning,
        };
        let mut ts = None;
        if let Some(cost) = msg.get("cost").and_then(Value::as_f64) {
            cost_sum += cost;
            has_cost = true;
        }
        if let Some(model) = msg.get("modelID").and_then(Value::as_str) {
            summary.model = Some(model.to_owned());
        }
        if let Some(time) = msg.get("time").and_then(Value::as_object) {
            if let (Some(created), Some(first)) = (
                time.get("created").and_then(Value::as_i64),
                time.get("firstToken").and_then(Value::as_i64),
            ) && first >= created
            {
                let ttft = u64::try_from(first - created).unwrap_or(0);
                ttft_sum = ttft_sum.saturating_add(u128::from(ttft));
                ttft_count = ttft_count.saturating_add(1);
            }
            if let Some(ms) = time
                .get("completed")
                .or_else(|| time.get("created"))
                .and_then(Value::as_i64)
            {
                ts = DateTime::from_timestamp_millis(ms);
            }
        }
        summary.record_turn(
            ts,
            turn_usage,
            Some(ContextOccupancy {
                context_tokens: turn_usage.total_input(),
                context_window: None,
            }),
        );
    }

    if summary.turns == 0 {
        return None;
    }
    summary.avg_ttft_ms = u64::try_from(ttft_sum.checked_div(u128::from(ttft_count)).unwrap_or(0))
        .ok()
        .filter(|_| ttft_count > 0);
    summary.reported_cost_usd = has_cost.then_some(cost_sum);
    Some(summary)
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
    let Ok(entries) = fs::read_dir(brain_dir) else {
        return Vec::new();
    };
    let mut found: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let transcript = dir.join(".system_generated/logs/transcript.jsonl");
        if let Ok(meta) = fs::metadata(&transcript)
            && meta.is_file()
        {
            let id = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((modified, id, transcript));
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

        let opencode = r#"{"messages":[{"modelID":"claude-sonnet","cost":0.015,"tokens":{"input":1722,"output":1002,"reasoning":955,"cache":{"read":119680,"write":0}},"time":{"created":1000,"firstToken":3200,"completed":5000}}]}"#;
        let parsed_oc = parse_opencode_export_bytes("ses_1", opencode.as_bytes()).expect("oc");
        assert_eq!(parsed_oc.usage.cache_read, 119_680);
        assert_eq!(parsed_oc.usage.reasoning_output, 955);
        assert_eq!(parsed_oc.avg_ttft_ms, Some(2200));
        assert_eq!(parsed_oc.reported_cost_usd, Some(0.015));
    }
}
