//! Direct read-only SQLite telemetry reader for `OpenCode` (`opencode.db`).

use chrono::DateTime;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use toly_core::{
    CURRENT_PARSER_REVISION, ContextOccupancy, DynamicContextAttribution, SessionTelemetrySummary,
    TokenUsage, ToolCategory, estimate_tokens_from_bytes, extract_skill_name_from_path,
};

/// Busy timeout when reading a live WAL-mode `opencode.db`.
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_millis(200);
/// Candidate relative paths under a profile `state_root` where `opencode.db` may live.
const DB_CANDIDATES: [&str; 2] = [".local/share/opencode/opencode.db", "opencode/opencode.db"];

/// Accumulates normalized turn metrics from `OpenCode` message JSON objects (v1 export or v2 DB).
#[derive(Default)]
pub(crate) struct OpencodeAccumulator {
    summary: SessionTelemetrySummary,
    ttft_sum: u128,
    ttft_count: u64,
    cost_sum: f64,
    has_cost: bool,
}

impl OpencodeAccumulator {
    pub(crate) fn new(session_id: &str) -> Self {
        Self {
            summary: SessionTelemetrySummary {
                session_id: session_id.to_owned(),
                parser_revision: CURRENT_PARSER_REVISION,
                ..SessionTelemetrySummary::default()
            },
            ..Self::default()
        }
    }

    pub(crate) fn push_message(&mut self, msg: &Value) {
        let Some(tokens) = msg.get("tokens").and_then(Value::as_object) else {
            return;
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
        if let Some(cost) = msg.get("cost").and_then(Value::as_f64) {
            self.cost_sum += cost;
            self.has_cost = true;
        }
        if let Some(model) = msg
            .get("model")
            .and_then(|m| m.get("id"))
            .and_then(Value::as_str)
            .or_else(|| msg.get("modelID").and_then(Value::as_str))
        {
            self.summary.model = Some(model.to_owned());
        }
        let mut ts = None;
        if let Some(time) = msg.get("time").and_then(Value::as_object) {
            if let (Some(created), Some(first)) = (
                time.get("created").and_then(Value::as_i64),
                time.get("firstToken").and_then(Value::as_i64),
            ) && first >= created
            {
                let ttft = u64::try_from(first - created).unwrap_or(0);
                self.ttft_sum = self.ttft_sum.saturating_add(u128::from(ttft));
                self.ttft_count = self.ttft_count.saturating_add(1);
            }
            if let Some(ms) = time
                .get("completed")
                .or_else(|| time.get("created"))
                .and_then(Value::as_i64)
            {
                ts = DateTime::from_timestamp_millis(ms);
            }
        }
        if let Some(version) = msg.get("version").and_then(Value::as_str) {
            self.summary.harness_version = Some(version.to_owned());
        }
        let is_summary_turn = msg.get("summary").and_then(Value::as_bool).unwrap_or(false);
        self.summary.record_turn_with_kind(
            ts,
            turn_usage,
            Some(ContextOccupancy {
                context_tokens: turn_usage.total_input(),
                context_window: None,
            }),
            is_summary_turn,
        );
    }

    pub(crate) fn finish(mut self) -> Option<SessionTelemetrySummary> {
        if self.summary.turns == 0 {
            return None;
        }
        self.summary.sanitize_compactions();
        self.summary.avg_ttft_ms = u64::try_from(
            self.ttft_sum
                .checked_div(u128::from(self.ttft_count))
                .unwrap_or(0),
        )
        .ok()
        .filter(|_| self.ttft_count > 0);
        self.summary.reported_cost_usd = self.has_cost.then_some(self.cost_sum);
        Some(self.summary)
    }
}

/// Parses `opencode export <session_id>` JSON bytes into a session telemetry summary.
#[must_use]
pub(crate) fn parse_export_bytes(
    session_id: &str,
    bytes: &[u8],
) -> Option<SessionTelemetrySummary> {
    let root = serde_json::from_slice::<Value>(bytes).ok()?;
    let messages = root.get("messages").and_then(Value::as_array)?;
    let mut acc = OpencodeAccumulator::new(session_id);
    for msg in messages {
        acc.push_message(msg);
    }
    acc.finish()
}

/// Collects up to `max_sessions` recent `OpenCode` sessions directly from `opencode.db`.
pub(crate) fn collect_sessions_from_db(
    state_root: &Path,
    max_sessions: usize,
) -> Vec<SessionTelemetrySummary> {
    let Some(db_path) = find_db_path(state_root) else {
        return Vec::new();
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(&db_path, flags) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(SQLITE_BUSY_TIMEOUT);
    let tables = list_tables(&conn);

    if tables.contains("session_v2") && tables.contains("session_message") {
        let part_sql = tables.contains("session_part").then_some(
            "SELECT data FROM session_part WHERE session_id = ?1 AND type = 'tool' ORDER BY ordinal ASC",
        );
        read_sessions(
            &conn,
            "SELECT id FROM session_v2 ORDER BY time_updated DESC LIMIT ?1",
            "SELECT data FROM session_message WHERE session_id = ?1 AND type = 'assistant' ORDER BY seq ASC, time_created ASC",
            part_sql,
            max_sessions,
        )
    } else if tables.contains("session") && tables.contains("message") {
        let part_sql = tables
            .contains("part")
            .then_some("SELECT data FROM part WHERE session_id = ?1 ORDER BY time_created ASC");
        read_sessions(
            &conn,
            "SELECT id FROM session ORDER BY time_updated DESC LIMIT ?1",
            "SELECT data FROM message WHERE session_id = ?1 ORDER BY time_created ASC",
            part_sql,
            max_sessions,
        )
    } else {
        Vec::new()
    }
}

fn find_db_path(state_root: &Path) -> Option<PathBuf> {
    DB_CANDIDATES
        .iter()
        .map(|rel| state_root.join(rel))
        .find(|path| path.is_file())
}

fn list_tables(conn: &Connection) -> HashSet<String> {
    let Ok(mut stmt) = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'") else {
        return HashSet::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return HashSet::new();
    };
    rows.flatten().collect()
}

fn read_sessions(
    conn: &Connection,
    session_sql: &str,
    message_sql: &str,
    part_sql: Option<&str>,
    max_sessions: usize,
) -> Vec<SessionTelemetrySummary> {
    let Ok(limit) = i64::try_from(max_sessions) else {
        return Vec::new();
    };
    let Ok(mut ses_stmt) = conn.prepare(session_sql) else {
        return Vec::new();
    };
    let Ok(ses_ids) = ses_stmt.query_map(params![limit], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    let Ok(mut msg_stmt) = conn.prepare(message_sql) else {
        return Vec::new();
    };
    let mut part_stmt = part_sql.and_then(|sql| conn.prepare(sql).ok());

    let mut out = Vec::new();
    for session_id in ses_ids.flatten() {
        let Ok(rows) = msg_stmt.query_map(params![&session_id], |row| row.get::<_, String>(0))
        else {
            continue;
        };
        let mut acc = OpencodeAccumulator::new(&session_id);
        for raw in rows.flatten() {
            if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                acc.push_message(&msg);
            }
        }
        if let Some(mut summary) = acc.finish() {
            if let Some(stmt) = part_stmt.as_mut()
                && let Ok(part_rows) =
                    stmt.query_map(params![&session_id], |row| row.get::<_, String>(0))
            {
                for raw in part_rows.flatten() {
                    if let Ok(part) = serde_json::from_str::<Value>(&raw) {
                        record_opencode_tool_part(&part, &mut summary.attribution);
                    }
                }
            }
            out.push(summary);
        }
    }
    out
}

fn record_opencode_tool_part(part: &Value, attribution: &mut DynamicContextAttribution) {
    if part.get("type").and_then(Value::as_str) != Some("tool") {
        return;
    }
    let Some(name) = part
        .get("name")
        .or_else(|| part.get("tool"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let (cat, server) = ToolCategory::classify(name);
    let state = part.get("state").and_then(Value::as_object);
    let input_val = state.and_then(|s| s.get("input"));
    let output_val = state.and_then(|s| s.get("output"));
    let input_est = input_val.map_or(0, json_tokens_est);
    let result_est = output_val.map_or(0, json_tokens_est);
    attribution.record_call(cat, server.as_deref(), input_est);
    if result_est > 0 {
        attribution.record_result(cat, server.as_deref(), result_est);
    }
    if let Some(path) = input_val
        .and_then(|v| v.get("path").or_else(|| v.get("filePath")))
        .and_then(Value::as_str)
        && let Some(skill) = extract_skill_name_from_path(path)
    {
        attribution.record_skill_load(&skill, result_est.max(input_est));
    }
}

fn json_tokens_est(val: &Value) -> u64 {
    let bytes = match val {
        Value::String(text) => text.len() as u64,
        _ => serde_json::to_string(val).map_or(0, |s| s.len() as u64),
    };
    estimate_tokens_from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_v2_wal_database_concurrently_without_blocking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_dir = dir.path().join(".local/share/opencode");
        fs::create_dir_all(&db_dir).expect("mkdir");
        let db_path = db_dir.join("opencode.db");

        let writer = Connection::open(&db_path).expect("open writer");
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                 CREATE TABLE session_message (
                     id TEXT PRIMARY KEY,
                     session_id TEXT,
                     type TEXT,
                     seq INTEGER,
                     time_created INTEGER,
                     data TEXT
                 );
                 INSERT INTO session_v2 (id, time_updated) VALUES ('ses_v2', 2000);
                 INSERT INTO session_message (id, session_id, type, seq, time_created, data)
                 VALUES (
                     'msg_1',
                     'ses_v2',
                     'assistant',
                     1,
                     1500,
                     '{\"model\":{\"id\":\"nvidia/nemotron:free\"},\"cost\":0.02,\"tokens\":{\"input\":1200,\"output\":80,\"reasoning\":30,\"cache\":{\"read\":400,\"write\":100}},\"time\":{\"created\":1000,\"firstToken\":1450,\"completed\":1500}}'
                 );",
            )
            .expect("seed v2");

        let sessions = collect_sessions_from_db(dir.path(), 5);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "ses_v2");
        assert_eq!(sessions[0].model.as_deref(), Some("nvidia/nemotron:free"));
        assert_eq!(sessions[0].usage.uncached_input, 1_200);
        assert_eq!(sessions[0].usage.cache_read, 400);
        assert_eq!(sessions[0].usage.cache_write_total(), 100);
        assert_eq!(sessions[0].usage.reasoning_output, 30);
        assert_eq!(sessions[0].avg_ttft_ms, Some(450));
        assert_eq!(sessions[0].reported_cost_usd, Some(0.02));
        drop(writer);
    }

    #[test]
    fn reads_v1_legacy_database() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_dir = dir.path().join("opencode");
        fs::create_dir_all(&db_dir).expect("mkdir");
        let db_path = db_dir.join("opencode.db");

        let writer = Connection::open(&db_path).expect("open writer");
        writer
            .execute_batch(
                "CREATE TABLE session (id TEXT PRIMARY KEY, time_updated INTEGER);
                 CREATE TABLE message (
                     id TEXT PRIMARY KEY,
                     session_id TEXT,
                     time_created INTEGER,
                     data TEXT
                 );
                 INSERT INTO session (id, time_updated) VALUES ('ses_v1', 3000);
                 INSERT INTO message (id, session_id, time_created, data)
                 VALUES (
                     'm1',
                     'ses_v1',
                     3000,
                     '{\"modelID\":\"claude-sonnet\",\"cost\":0.01,\"tokens\":{\"input\":500,\"output\":50,\"reasoning\":0,\"cache\":{\"read\":1000,\"write\":0}},\"time\":{\"created\":2000,\"firstToken\":2300,\"completed\":3000}}'
                 );",
            )
            .expect("seed v1");

        let sessions = collect_sessions_from_db(dir.path(), 5);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "ses_v1");
        assert_eq!(sessions[0].model.as_deref(), Some("claude-sonnet"));
        assert_eq!(sessions[0].avg_ttft_ms, Some(300));
        assert_eq!(sessions[0].reported_cost_usd, Some(0.01));
    }
}
