//! Reading saved and active Codex sessions from `CODEX_HOME`.

#[cfg(unix)]
use crate::isolation::ProfileEnvironment;
use crate::process_scan::scan_profile_activity;
use crate::provider::{ProviderSession, SessionQuery, SessionState};
use crate::session_util::{clean_title, finalize_sessions, matches_directory, mtime_utc};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use toly_core::{ProviderKind, SessionId};

/// Index file recording Codex session IDs, titles, and update timestamps.
const SESSION_INDEX_FILE: &str = "session_index.jsonl";
/// Directory holding per-day session rollout transcripts.
const SESSIONS_DIR: &str = "sessions";
/// Directory holding active writer lock files (`<session-id>.lock`).
const WRITER_LOCKS_DIR: &str = "thread-writer-locks";

/// Reports whether `session_id` holds a writer lock or explicit live `--resume` process in `profile`.
#[cfg(unix)]
pub(super) fn is_session_active(profile: &ProfileEnvironment, session_id: &SessionId) -> bool {
    let lock_path = profile
        .state_root()
        .join(WRITER_LOCKS_DIR)
        .join(format!("{}.lock", session_id.as_str()));
    lock_path.is_file()
        || scan_profile_activity(ProviderKind::Codex, profile, false)
            .explicit_ids
            .contains(session_id)
}

#[derive(Deserialize)]
struct IndexEntry {
    id: String,
    #[serde(default)]
    thread_name: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct RolloutHeader {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    payload: Option<RolloutPayload>,
}

#[derive(Deserialize)]
struct RolloutPayload {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    cwd: Option<PathBuf>,
}

/// Lists Codex sessions from `<CODEX_HOME>/session_index.jsonl`, enriching `cwd` and lock state.
pub(super) fn list_sessions(query: &SessionQuery<'_>) -> Vec<ProviderSession> {
    if query.limit == 0 {
        return Vec::new();
    }
    let state_root = query.profile.state_root();
    let index_path = state_root.join(SESSION_INDEX_FILE);
    let Ok(raw) = fs::read_to_string(&index_path) else {
        return Vec::new();
    };

    let active_locks = read_active_locks(&state_root.join(WRITER_LOCKS_DIR));
    let activity = scan_profile_activity(ProviderKind::Codex, query.profile, false);
    let cwds = read_session_cwds(&state_root.join(SESSIONS_DIR));
    let fallback_ts = mtime_utc(&index_path);

    let mut by_id: HashMap<SessionId, ProviderSession> = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<IndexEntry>(trimmed) else {
            continue;
        };
        let Ok(id) = SessionId::parse(&entry.id) else {
            continue;
        };
        let updated_at = entry
            .updated_at
            .as_deref()
            .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
            .map_or(fallback_ts, |dt| dt.with_timezone(&Utc));
        let directory = cwds.get(&id).cloned();
        if !matches_directory(directory.as_deref(), query.directory) {
            continue;
        }
        let state = if active_locks.contains(&id) || activity.explicit_ids.contains(&id) {
            SessionState::Active
        } else {
            SessionState::Saved
        };
        let session = ProviderSession {
            id: id.clone(),
            title: entry.thread_name.as_deref().and_then(clean_title),
            directory,
            updated_at,
            state,
        };
        by_id
            .entry(id)
            .and_modify(|prev| {
                if session.updated_at >= prev.updated_at {
                    *prev = session.clone();
                }
            })
            .or_insert(session);
    }

    finalize_sessions(by_id.into_values().collect(), query.limit)
}

fn read_active_locks(dir: &Path) -> HashSet<SessionId> {
    let Ok(entries) = fs::read_dir(dir) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("lock") {
                return None;
            }
            let stem = path.file_stem()?.to_str()?;
            SessionId::parse(stem).ok()
        })
        .collect()
}

fn read_session_cwds(sessions_dir: &Path) -> HashMap<SessionId, PathBuf> {
    let mut cwds = HashMap::new();
    collect_rollout_cwds(sessions_dir, 0, &mut cwds);
    cwds
}

/// Walks `sessions/YYYY/MM/DD/*.jsonl` (max depth 4) and reads the first line's `session_meta`.
fn collect_rollout_cwds(dir: &Path, depth: usize, out: &mut HashMap<SessionId, PathBuf>) {
    const MAX_DEPTH: usize = 4;
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rollout_cwds(&path, depth + 1, out);
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let mut first_line = String::new();
        if BufReader::new(file).read_line(&mut first_line).is_err() {
            continue;
        }
        let Ok(header) = serde_json::from_str::<RolloutHeader>(&first_line) else {
            continue;
        };
        if header.kind != "session_meta" {
            continue;
        }
        if let Some(payload) = header.payload
            && let (Some(id_raw), Some(cwd)) = (payload.id, payload.cwd)
            && let Ok(id) = SessionId::parse(&id_raw)
        {
            out.insert(id, cwd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation::{IsolationStrategy, ProfileEnvironment};
    use crate::session_util::TestCaller;
    use tempfile::TempDir;

    #[test]
    fn reads_codex_sessions_filters_by_cwd_and_marks_locks() {
        let dir = TempDir::new().expect("tempdir");
        let state = dir.path();
        fs::write(
            state.join(SESSION_INDEX_FILE),
            concat!(
                "{\"id\":\"01a2343b-7a3b-7bf0-a1cc-4d02cf6075e5\",\"thread_name\":\"First task\",\"updated_at\":\"2026-12-01T10:00:00Z\"}\n",
                "{\"id\":\"01a23442-f554-7b30-a605-bd5f8417fe6d\",\"thread_name\":\"Second task\",\"updated_at\":\"2026-12-01T12:00:00Z\"}\n"
            ),
        )
        .expect("write index");

        let rollout_dir = state.join("sessions/2026/12/01");
        fs::create_dir_all(&rollout_dir).expect("rollout dir");
        fs::write(
            rollout_dir.join("rollout-1.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"01a2343b-7a3b-7bf0-a1cc-4d02cf6075e5\",\"cwd\":\"/repo/a\"}}\n",
        )
        .expect("write rollout 1");
        fs::write(
            rollout_dir.join("rollout-2.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"01a23442-f554-7b30-a605-bd5f8417fe6d\",\"cwd\":\"/repo/b\"}}\n",
        )
        .expect("write rollout 2");

        let locks_dir = state.join(WRITER_LOCKS_DIR);
        fs::create_dir_all(&locks_dir).expect("locks dir");
        fs::write(
            locks_dir.join("01a23442-f554-7b30-a605-bd5f8417fe6d.lock"),
            "",
        )
        .expect("write lock");

        let profile = ProfileEnvironment::new(
            state.to_path_buf(),
            IsolationStrategy::NativeEnvVar {
                var_name: "CODEX_HOME",
            },
        );
        let all = list_sessions(&SessionQuery {
            executable: Path::new("codex"),
            profile: &profile,
            directory: None,
            limit: 10,
            caller: &TestCaller,
        });
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id.as_str(), "01a23442-f554-7b30-a605-bd5f8417fe6d");
        assert_eq!(all[0].state, SessionState::Active);
        assert_eq!(all[1].state, SessionState::Saved);

        let filtered = list_sessions(&SessionQuery {
            executable: Path::new("codex"),
            profile: &profile,
            directory: Some(Path::new("/repo/a")),
            limit: 10,
            caller: &TestCaller,
        });
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].title.as_deref(), Some("First task"));
    }
}
