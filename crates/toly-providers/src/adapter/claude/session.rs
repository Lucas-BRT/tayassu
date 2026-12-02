//! Reading saved Claude Code sessions from `<CLAUDE_CONFIG_DIR>/projects`.

use crate::process_scan::scan_profile_activity;
use crate::provider::{ProviderSession, SessionQuery, SessionState};
use crate::session_util::{clean_title, finalize_sessions, matches_directory, mtime_utc};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use toly_core::{ProviderKind, SessionId};

/// Subdirectory inside `CLAUDE_CONFIG_DIR` holding per-project JSONL transcripts.
const PROJECTS_DIR: &str = "projects";
/// Optional index written by Claude Code inside each project folder.
const SESSIONS_INDEX_FILE: &str = "sessions-index.json";
/// Maximum lines scanned per `.jsonl` transcript when extracting metadata.
const MAX_SCAN_LINES: usize = 30;

#[derive(Deserialize)]
struct SessionsIndex {
    #[serde(default)]
    entries: Vec<IndexEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    session_id: String,
    #[serde(default)]
    first_prompt: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    project_path: Option<PathBuf>,
    #[serde(default)]
    modified: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonlRecord {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    last_prompt: Option<String>,
    #[serde(default)]
    message: Option<UserMessage>,
}

#[derive(Deserialize)]
struct UserMessage {
    #[serde(default)]
    content: Option<serde_json::Value>,
}

/// Lists Claude Code sessions under `<state_root>/projects/`.
pub(super) fn list_sessions(query: &SessionQuery<'_>) -> Vec<ProviderSession> {
    if query.limit == 0 {
        return Vec::new();
    }
    let projects_root = query.profile.state_root().join(PROJECTS_DIR);
    if !projects_root.is_dir() {
        return Vec::new();
    }

    let project_dirs = if let Some(dir) = query.directory {
        let encoded = encode_project_path(dir);
        let candidate = projects_root.join(encoded);
        if candidate.is_dir() {
            vec![candidate]
        } else {
            list_subdirs(&projects_root)
        }
    } else {
        list_subdirs(&projects_root)
    };

    let activity = scan_profile_activity(ProviderKind::Claude, query.profile, true);
    let mut by_id: HashMap<SessionId, ProviderSession> = HashMap::new();
    for dir in project_dirs {
        collect_project_dir(&dir, query.directory, &mut by_id);
    }
    for session in by_id.values_mut() {
        let needle = session.id.as_str();
        if activity.explicit_ids.contains(&session.id)
            || activity
                .open_fds
                .iter()
                .any(|p| p.to_string_lossy().contains(needle))
        {
            session.state = SessionState::Active;
        }
    }

    finalize_sessions(by_id.into_values().collect(), query.limit)
}

fn encode_project_path(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect()
}

fn list_subdirs(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn collect_project_dir(
    dir: &Path,
    filter_dir: Option<&Path>,
    out: &mut HashMap<SessionId, ProviderSession>,
) {
    let index_path = dir.join(SESSIONS_INDEX_FILE);
    if let Ok(raw) = fs::read_to_string(&index_path)
        && let Ok(index) = serde_json::from_str::<SessionsIndex>(&raw)
    {
        let fallback_ts = mtime_utc(&index_path);
        for entry in index.entries {
            let Ok(id) = SessionId::parse(&entry.session_id) else {
                continue;
            };
            if !matches_directory(entry.project_path.as_deref(), filter_dir) {
                continue;
            }
            let updated_at = entry
                .modified
                .as_deref()
                .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
                .map_or(fallback_ts, |dt| dt.with_timezone(&Utc));
            let title = entry
                .summary
                .as_deref()
                .or(entry.first_prompt.as_deref())
                .and_then(clean_title);
            insert_newest(
                out,
                ProviderSession {
                    id,
                    title,
                    directory: entry.project_path,
                    updated_at,
                    state: SessionState::Saved,
                },
            );
        }
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") || !path.is_file() {
            continue;
        }
        if let Some(session) = read_jsonl_session(&path)
            && matches_directory(session.directory.as_deref(), filter_dir)
        {
            insert_newest(out, session);
        }
    }
}

fn insert_newest(out: &mut HashMap<SessionId, ProviderSession>, session: ProviderSession) {
    out.entry(session.id.clone())
        .and_modify(|prev| {
            if session.updated_at > prev.updated_at {
                *prev = session.clone();
            } else if prev.title.is_none() && session.title.is_some() {
                prev.title.clone_from(&session.title);
            }
        })
        .or_insert(session);
}

fn read_jsonl_session(path: &Path) -> Option<ProviderSession> {
    let stem = path.file_stem()?.to_str()?;
    let mut id = SessionId::parse(stem).ok();
    let mut cwd: Option<PathBuf> = None;
    let mut title: Option<String> = None;
    let mut latest_ts: Option<DateTime<Utc>> = None;

    let file = fs::File::open(path).ok()?;
    for line in BufReader::new(file)
        .lines()
        .take(MAX_SCAN_LINES)
        .map_while(Result::ok)
    {
        let Ok(rec) = serde_json::from_str::<JsonlRecord>(&line) else {
            continue;
        };
        if id.is_none()
            && let Some(raw_id) = rec.session_id.as_deref()
        {
            id = SessionId::parse(raw_id).ok();
        }
        if cwd.is_none() && rec.cwd.is_some() {
            cwd = rec.cwd;
        }
        if let Some(ts_str) = rec.timestamp.as_deref()
            && let Ok(dt) = DateTime::parse_from_rfc3339(ts_str)
        {
            latest_ts = Some(dt.with_timezone(&Utc));
        }
        if title.is_none() {
            if rec.kind.as_deref() == Some("user")
                && let Some(msg) = rec.message
                && let Some(content) = msg.content
            {
                title = extract_message_text(&content)
                    .as_deref()
                    .and_then(clean_title);
            } else if let Some(last) = rec.last_prompt.as_deref() {
                title = clean_title(last);
            }
        }
    }

    Some(ProviderSession {
        id: id?,
        title,
        directory: cwd,
        updated_at: latest_ts.unwrap_or_else(|| mtime_utc(path)),
        state: SessionState::Saved,
    })
}

fn extract_message_text(value: &serde_json::Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    value
        .as_array()?
        .iter()
        .find_map(|item| item.get("text").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation::{IsolationStrategy, ProfileEnvironment};
    use crate::session_util::TestCaller;
    use tempfile::TempDir;

    #[test]
    fn reads_claude_sessions_from_index_and_jsonl() {
        let dir = TempDir::new().expect("tempdir");
        let state = dir.path();
        let proj = state.join("projects/-repo-app");
        fs::create_dir_all(&proj).expect("proj dir");
        fs::write(
            proj.join(SESSIONS_INDEX_FILE),
            r#"{"entries":[{"sessionId":"52b5f9f1-87f7-41c9-a126-08096f396a66","firstPrompt":"Fix auth bug","projectPath":"/repo/app","modified":"2026-12-01T14:00:00Z"}]}"#,
        )
        .expect("write index");
        fs::write(
            proj.join("34c54250-5999-413b-b621-f89b45abf791.jsonl"),
            "{\"type\":\"user\",\"sessionId\":\"34c54250-5999-413b-b621-f89b45abf791\",\"cwd\":\"/repo/app\",\"timestamp\":\"2026-12-01T15:00:00Z\",\"message\":{\"content\":\"Add tests\"}}\n",
        )
        .expect("write jsonl");

        let profile = ProfileEnvironment::new(
            state.to_path_buf(),
            IsolationStrategy::NativeEnvVar {
                var_name: "CLAUDE_CONFIG_DIR",
            },
        );
        let listed = list_sessions(&SessionQuery {
            executable: Path::new("claude"),
            profile: &profile,
            directory: Some(Path::new("/repo/app")),
            limit: 10,
            caller: &TestCaller,
        });
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].title.as_deref(), Some("Add tests"));
        assert_eq!(listed[1].title.as_deref(), Some("Fix auth bug"));
    }
}
