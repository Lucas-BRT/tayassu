//! Passive per-account and per-session telemetry extraction from local provider logs.
//!
//! Only numeric token, cache, context-occupancy, timing, cost, model, and timestamp
//! fields are read. Prompt, thinking, and response text are never retained.

use crate::opencode_telemetry::{collect_sessions_from_db, parse_export_bytes};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use toly_core::{
    AccountConfig, AccountTelemetrySummary, CURRENT_PARSER_REVISION, ContextOccupancy,
    DynamicContextAttribution, ProviderKind, SessionTelemetrySummary, TokenUsage, ToolCategory,
    default_model_profile, estimate_tokens_from_bytes, extract_skill_name_from_path,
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
    summary.static_overhead = crate::overhead::scan_static_overhead(account.provider, &state_root);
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

struct ClaudeTurnEntry {
    timestamp: Option<DateTime<Utc>>,
    usage: TokenUsage,
    context: Option<ContextOccupancy>,
    model: Option<String>,
    after_compact_boundary: bool,
}

#[derive(Default)]
struct ClaudeTranscriptAccumulator {
    cost_sum: f64,
    has_cost: bool,
    cli_version: Option<String>,
    pending_compact_boundary: bool,
    entries: Vec<ClaudeTurnEntry>,
    index_by_id: HashMap<String, usize>,
    last_model: Option<String>,
    attribution: DynamicContextAttribution,
    seen_tool_uses: HashMap<String, (ToolCategory, Option<String>, Option<String>)>,
}

impl ClaudeTranscriptAccumulator {
    fn push_line(&mut self, obj: &Value) {
        if let Some(version) = obj.get("version").and_then(Value::as_str) {
            self.cli_version = Some(version.to_owned());
        }
        if obj.get("type").and_then(Value::as_str) == Some("system")
            && obj.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
        {
            self.pending_compact_boundary = true;
        }
        if let Some(cost) = obj.get("costUSD").and_then(Value::as_f64) {
            self.cost_sum += cost;
            self.has_cost = true;
        }
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            return;
        };
        if let Some(content) = msg.get("content").and_then(Value::as_array) {
            self.record_claude_content_blocks(content);
        }
        let Some(usage) = msg.get("usage").and_then(Value::as_object) else {
            return;
        };
        let turn_usage = parse_claude_usage(usage);
        let model_name = msg.get("model").and_then(Value::as_str);
        if model_name == Some("<synthetic>") && turn_usage.total_input() == 0 {
            return;
        }
        if let Some(model) = model_name {
            self.last_model = Some(model.to_owned());
        }
        let ts = obj.get("timestamp").and_then(parse_timestamp);
        let ctx_tokens = turn_usage.total_input();
        let ctx = (ctx_tokens > 0).then_some(ContextOccupancy {
            context_tokens: ctx_tokens,
            context_window: claude_context_window(
                model_name.or(self.last_model.as_deref()),
                ctx_tokens,
            ),
        });
        let dedup_id = msg
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                obj.get("requestId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            });
        self.upsert_entry(dedup_id, ts, turn_usage, ctx, model_name);
    }

    fn upsert_entry(
        &mut self,
        dedup_id: Option<&str>,
        ts: Option<DateTime<Utc>>,
        turn_usage: TokenUsage,
        ctx: Option<ContextOccupancy>,
        model_name: Option<&str>,
    ) {
        if let Some(id) = dedup_id
            && let Some(&existing_idx) = self.index_by_id.get(id)
        {
            let existing = &mut self.entries[existing_idx];
            if turn_usage.output >= existing.usage.output
                && turn_usage.total_input() >= existing.usage.total_input()
            {
                existing.usage = turn_usage;
                existing.context = ctx.or(existing.context);
                if ts.is_some() {
                    existing.timestamp = ts;
                }
            }
            if existing.model.is_none() {
                existing.model = model_name.map(str::to_owned);
            }
            if std::mem::take(&mut self.pending_compact_boundary) {
                existing.after_compact_boundary = true;
            }
            return;
        }

        let entry_idx = self.entries.len();
        if let Some(id) = dedup_id {
            self.index_by_id.insert(id.to_owned(), entry_idx);
        }
        self.entries.push(ClaudeTurnEntry {
            timestamp: ts,
            usage: turn_usage,
            context: ctx,
            model: model_name.map(str::to_owned),
            after_compact_boundary: std::mem::take(&mut self.pending_compact_boundary),
        });
    }

    fn record_claude_content_blocks(&mut self, content: &[Value]) {
        for block in content {
            let Some(block_type) = block.get("type").and_then(Value::as_str) else {
                continue;
            };
            if block_type == "tool_use" {
                let Some(name) = block.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let (cat, server) = ToolCategory::classify(name);
                let input_val = block.get("input");
                let input_est = input_val.map_or(0, json_value_tokens_est);
                let skill_name = claude_skill_from_tool(name, input_val);
                let tool_id = block.get("id").and_then(Value::as_str);
                if let Some(id) = tool_id
                    && self.seen_tool_uses.contains_key(id)
                {
                    continue;
                }
                self.attribution
                    .record_call(cat, server.as_deref(), input_est);
                if let Some(id) = tool_id {
                    self.seen_tool_uses
                        .insert(id.to_owned(), (cat, server, skill_name));
                }
            } else if block_type == "tool_result" {
                let result_est = block.get("content").map_or(0, json_value_tokens_est);
                if let Some(id) = block.get("tool_use_id").and_then(Value::as_str)
                    && let Some((cat, server, skill)) = self.seen_tool_uses.get(id).cloned()
                {
                    self.attribution
                        .record_result(cat, server.as_deref(), result_est);
                    if let Some(skill_name) = skill {
                        self.attribution.record_skill_load(&skill_name, result_est);
                    }
                }
            }
        }
    }

    fn finish(self, session_id: &str) -> Option<SessionTelemetrySummary> {
        let mut summary = SessionTelemetrySummary {
            session_id: session_id.to_owned(),
            parser_revision: CURRENT_PARSER_REVISION,
            ..SessionTelemetrySummary::default()
        };
        let mut native = NativeCompactions::default();
        for entry in self.entries {
            if entry.after_compact_boundary {
                native.pending = true;
            }
            if let Some(context) = entry.context {
                native.record(
                    &mut summary,
                    entry.model.as_deref(),
                    self.cli_version.as_deref(),
                    context,
                );
            }
            summary.record_turn(entry.timestamp, entry.usage, entry.context);
            if let Some(model) = entry.model {
                summary.model = Some(model);
            }
        }
        summary.harness_version = self.cli_version;
        summary.attribution = self.attribution;
        summary.sanitize_compactions();
        summary.reported_cost_usd = self.has_cost.then_some(self.cost_sum);
        (summary.turns > 0).then_some(summary)
    }
}

fn json_value_tokens_est(val: &Value) -> u64 {
    let bytes = match val {
        Value::String(text) => text.len() as u64,
        _ => serde_json::to_string(val).map_or(0, |s| s.len() as u64),
    };
    estimate_tokens_from_bytes(bytes)
}

fn claude_skill_from_tool(name: &str, input: Option<&Value>) -> Option<String> {
    let obj = input?.as_object()?;
    if name.eq_ignore_ascii_case("skill") {
        return obj
            .get("skill")
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    obj.get("file_path")
        .or_else(|| obj.get("path"))
        .and_then(Value::as_str)
        .and_then(extract_skill_name_from_path)
}

fn parse_claude_usage(usage: &serde_json::Map<String, Value>) -> TokenUsage {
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
    TokenUsage {
        uncached_input: uncached,
        cache_read,
        cache_write_5m: five_min_write,
        cache_write_1h: one_hour_write,
        cache_write_unknown: write_unknown,
        output,
        reasoning_output,
    }
}

/// Parses Claude Code project `.jsonl` transcript bytes into a session telemetry summary.
///
/// Streaming content blocks belonging to the same API response share `message.id` or `requestId`
/// and repeat the same `usage` object; those rows are merged into a single turn so totals and
/// per-turn histories are never inflated.
#[must_use]
pub fn parse_claude_transcript_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut acc = ClaudeTranscriptAccumulator::default();
    for line in text.lines() {
        if let Ok(obj) = serde_json::from_str::<Value>(line) {
            acc.push_line(&obj);
        }
    }
    acc.finish(session_id)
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
        parser_revision: CURRENT_PARSER_REVISION,
        ..SessionTelemetrySummary::default()
    };
    let mut last_total_seen: Option<u64> = None;
    let mut cli_version = None;
    let mut native = NativeCompactions::default();
    let mut codex_calls: HashMap<String, (ToolCategory, Option<String>, Option<String>)> =
        HashMap::new();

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
        if let Some(payload) = obj.get("payload").and_then(Value::as_object) {
            record_codex_tool_event(payload, &mut codex_calls, &mut summary.attribution);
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
        let (input_total, turn_usage) = parse_codex_token_usage(last);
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

    summary.harness_version = cli_version;
    summary.sanitize_compactions();
    (summary.turns > 0).then_some(summary)
}

fn parse_codex_token_usage(last: &serde_json::Map<String, Value>) -> (u64, TokenUsage) {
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
    (
        input_total,
        TokenUsage {
            uncached_input,
            cache_read: cached_read,
            cache_write_5m: 0,
            cache_write_1h: 0,
            cache_write_unknown,
            output,
            reasoning_output,
        },
    )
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
        parser_revision: CURRENT_PARSER_REVISION,
        ..SessionTelemetrySummary::default()
    };
    let mut cli_version = None;

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(version) = obj
            .get("cli_version")
            .or_else(|| obj.get("version"))
            .and_then(Value::as_str)
        {
            cli_version = Some(version.to_owned());
        }
        if let Some(calls) = obj.get("tool_calls").and_then(Value::as_array) {
            record_agy_tool_calls(calls, &mut summary.attribution);
        }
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
        let is_checkpoint = obj.get("type").and_then(Value::as_str) == Some("CHECKPOINT");
        let context = if is_checkpoint {
            // `CHECKPOINT` is agy's compaction summarizer call: its input_tokens + cache_read
            // reflect the pre-compaction prompt, while output_tokens is the compacted summary.
            (output > 0).then_some(ContextOccupancy {
                context_tokens: output,
                context_window: Some(window),
            })
        } else {
            Some(ContextOccupancy {
                context_tokens: input.saturating_add(cache_read),
                context_window: Some(window),
            })
        };
        summary.record_turn_with_kind(ts, turn_usage, context, is_checkpoint);
    }

    summary.harness_version = cli_version;
    summary.sanitize_compactions();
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
        parser_revision: CURRENT_PARSER_REVISION,
        ..SessionTelemetrySummary::default()
    };
    let mut current_window: Option<u64> = None;
    let mut ttft_sum: u128 = 0;
    let mut ttft_count: u64 = 0;
    let mut cli_version = None;

    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(version) = obj
            .get("cliVersion")
            .or_else(|| obj.get("version"))
            .and_then(Value::as_str)
        {
            cli_version = Some(version.to_owned());
        }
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
    summary.harness_version = cli_version;
    summary.sanitize_compactions();
    summary.avg_ttft_ms = u64::try_from(ttft_sum.checked_div(u128::from(ttft_count)).unwrap_or(0))
        .ok()
        .filter(|_| ttft_count > 0);
    Some(summary)
}

fn record_codex_tool_event(
    payload: &serde_json::Map<String, Value>,
    calls: &mut HashMap<String, (ToolCategory, Option<String>, Option<String>)>,
    attribution: &mut DynamicContextAttribution,
) {
    let ptype = payload.get("type").and_then(Value::as_str);
    if matches!(ptype, Some("function_call" | "custom_tool_call")) {
        let Some(name) = payload.get("name").and_then(Value::as_str) else {
            return;
        };
        let (cat, server) = ToolCategory::classify(name);
        let args = payload.get("arguments").or_else(|| payload.get("input"));
        let input_est = args.map_or(0, json_value_tokens_est);
        let skill = args
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .as_ref()
            .and_then(|v| claude_skill_from_tool(name, Some(v)));
        attribution.record_call(cat, server.as_deref(), input_est);
        if let Some(call_id) = payload.get("call_id").and_then(Value::as_str) {
            calls.insert(call_id.to_owned(), (cat, server, skill));
        }
    } else if matches!(
        ptype,
        Some("function_call_output" | "custom_tool_call_output")
    ) {
        let result_est = payload.get("output").map_or(0, json_value_tokens_est);
        if let Some(call_id) = payload.get("call_id").and_then(Value::as_str)
            && let Some((cat, server, skill)) = calls.get(call_id).cloned()
        {
            attribution.record_result(cat, server.as_deref(), result_est);
            if let Some(skill_name) = skill {
                attribution.record_skill_load(&skill_name, result_est);
            }
        }
    }
}

fn record_agy_tool_calls(calls: &[Value], attribution: &mut DynamicContextAttribution) {
    for call in calls {
        let Some(name) = call.get("name").and_then(Value::as_str) else {
            continue;
        };
        let (cat, mut server) = ToolCategory::classify(name);
        let args = call.get("args").and_then(Value::as_object);
        if server.is_none()
            && let Some(raw_server) = args
                .and_then(|a| a.get("ServerName").or_else(|| a.get("server_name")))
                .and_then(Value::as_str)
        {
            let cleaned = raw_server.trim_matches('"').trim();
            if !cleaned.is_empty() {
                server = Some(cleaned.to_owned());
            }
        }
        let input_est = call.get("args").map_or(0, json_value_tokens_est);
        attribution.record_call(cat, server.as_deref(), input_est);
        if let Some(path) = args
            .and_then(|a| a.get("Path").or_else(|| a.get("path")))
            .and_then(Value::as_str)
        {
            let cleaned = path.trim_matches('"');
            if let Some(skill) = extract_skill_name_from_path(cleaned) {
                attribution.record_skill_load(&skill, input_est.max(1));
            }
        }
    }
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

    #[test]
    fn claude_parser_deduplicates_streaming_blocks_by_message_id_and_captures_version() {
        let jsonl = concat!(
            r#"{"version":"2.1.332","timestamp":"2026-12-01T18:48:09.000Z","requestId":"req_1","message":{"id":"msg_1","model":"claude-sonnet-5-5","usage":{"input_tokens":2,"cache_creation_input_tokens":27069,"cache_read_input_tokens":30397,"output_tokens":10,"cache_creation":{"ephemeral_1h_input_tokens":27069,"ephemeral_5m_input_tokens":0}}}}"#,
            "\n",
            r#"{"version":"2.1.332","timestamp":"2026-12-01T18:48:09.500Z","requestId":"req_1","message":{"id":"msg_1","model":"claude-sonnet-5-5","usage":{"input_tokens":2,"cache_creation_input_tokens":27069,"cache_read_input_tokens":30397,"output_tokens":495,"cache_creation":{"ephemeral_1h_input_tokens":27069,"ephemeral_5m_input_tokens":0}}}}"#,
            "\n",
            r#"{"version":"2.1.332","timestamp":"2026-12-01T18:49:00.000Z","requestId":"req_2","message":{"id":"msg_2","model":"claude-sonnet-5-5","usage":{"input_tokens":5,"cache_creation_input_tokens":1500,"cache_read_input_tokens":57468,"output_tokens":200,"cache_creation":{"ephemeral_1h_input_tokens":1500,"ephemeral_5m_input_tokens":0}}}}"#,
            "\n"
        );
        let parsed = parse_claude_transcript_bytes("ses-dedup", jsonl.as_bytes()).expect("parsed");
        assert_eq!(parsed.turns, 2);
        assert_eq!(parsed.usage.cache_read, 30_397 + 57_468);
        assert_eq!(parsed.usage.cache_write_1h, 27_069 + 1_500);
        assert_eq!(parsed.usage.output, 495 + 200);
        assert_eq!(parsed.harness_version.as_deref(), Some("2.1.332"));
        assert_eq!(parsed.parser_revision, CURRENT_PARSER_REVISION);
    }

    #[test]
    fn sanitize_compactions_drops_rebound_and_high_hit_rewind_and_shifts_opencode_summary() {
        let opencode = concat!(
            r#"{"messages":["#,
            r#"{"modelID":"big-pickle","tokens":{"input":1000,"output":100,"cache":{"read":140000,"write":0}}},"#,
            r#"{"modelID":"big-pickle","summary":true,"tokens":{"input":14400,"output":2500,"cache":{"read":0,"write":0}}},"#,
            r#"{"modelID":"big-pickle","tokens":{"input":52000,"output":150,"cache":{"read":0,"write":0}}}"#,
            r#"]}"#
        );
        let parsed_oc = parse_opencode_export_bytes("oc-sum", opencode.as_bytes()).expect("oc");
        assert_eq!(parsed_oc.compaction_count(), 1);
        assert!(!parsed_oc.turn_history[1].compacted);
        assert!(parsed_oc.turn_history[1].is_summary_turn);
        assert!(parsed_oc.turn_history[2].compacted);
        assert_eq!(parsed_oc.latest_post_compact_tokens(), Some(52_000));

        // Transient rebound (140k -> 30k -> 135k) must not count as a compaction.
        let agy_rebound = concat!(
            r#"{"model":"gemini-4-hydrogen-medium","input_tokens":5000,"cache_read_tokens":135000,"output_tokens":200}"#,
            "\n",
            r#"{"model":"gemini-4-hydrogen-medium","input_tokens":30000,"cache_read_tokens":0,"output_tokens":100}"#,
            "\n",
            r#"{"model":"gemini-4-hydrogen-medium","input_tokens":5000,"cache_read_tokens":130000,"output_tokens":200}"#,
            "\n"
        );
        let parsed_rebound =
            parse_agy_transcript_bytes("agy-reb", agy_rebound.as_bytes()).expect("rebound");
        assert_eq!(parsed_rebound.compaction_count(), 0);
    }

    #[test]
    fn extracts_dynamic_mcp_tool_and_skill_attribution_across_claude_codex_and_agy() {
        let claude = concat!(
            r#"{"message":{"id":"m1","model":"claude-sonnet-5-5","content":[{"type":"tool_use","id":"tu1","name":"mcp__ai-memory__memory_query","input":{"query":"autocompact"}},{"type":"tool_use","id":"tu2","name":"Read","input":{"file_path":"/home/u/.claude/skills/chisle/SKILL.md"}}],"usage":{"input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":50}}}"#,
            "\n",
            r#"{"message":{"content":[{"type":"tool_result","tool_use_id":"tu1","content":"result payload 1234567890"},{"type":"tool_result","tool_use_id":"tu2","content":"skill body content 12345678901234567890"}]}}"#,
            "\n"
        );
        let parsed_cl = parse_claude_transcript_bytes("cl-attr", claude.as_bytes()).expect("cl");
        assert_eq!(parsed_cl.attribution.by_mcp_server["ai-memory"].calls, 1);
        assert!(parsed_cl.attribution.by_mcp_server["ai-memory"].result_tokens_est > 0);
        assert!(parsed_cl.attribution.by_skill["chisle"] > 0);

        let agy = r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-hydrogen-medium","input_tokens":1000,"cache_read_tokens":5000,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"gortex","ToolName":"search"}},{"name":"read_file","args":{"Path":"\"/home/u/.gemini/skills/rupicola/SKILL.md\""}}]}"#;
        let parsed_agy = parse_agy_transcript_bytes("agy-attr", agy.as_bytes()).expect("agy");
        assert_eq!(parsed_agy.attribution.by_mcp_server["gortex"].calls, 1);
        assert!(parsed_agy.attribution.by_skill["rupicola"] > 0);
    }

    #[test]
    fn agy_checkpoint_clears_pre_compaction_context_immediately() {
        let agy_after_compact = concat!(
            r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-neon-low","input_tokens":2000,"cache_read_tokens":293000,"output_tokens":500}"#,
            "\n",
            r#"{"type":"CHECKPOINT","input_tokens":2100,"cache_read_tokens":294700,"output_tokens":3000}"#,
            "\n"
        );
        let parsed =
            parse_agy_transcript_bytes("agy-ckpt", agy_after_compact.as_bytes()).expect("ckpt");
        assert_eq!(
            parsed.latest_context.map(|ctx| ctx.context_tokens),
            Some(3_000)
        );

        let agy_with_next_turn = format!(
            "{agy_after_compact}{}\n",
            r#"{"type":"PLANNER_RESPONSE","model":"gemini-4-neon-low","input_tokens":3600,"cache_read_tokens":20200,"output_tokens":1000}"#
        );
        let parsed_next =
            parse_agy_transcript_bytes("agy-ckpt-next", agy_with_next_turn.as_bytes())
                .expect("ckpt-next");
        assert_eq!(parsed_next.compaction_count(), 1);
    }
}
