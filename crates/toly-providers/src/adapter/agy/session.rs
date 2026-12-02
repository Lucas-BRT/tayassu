//! Reading saved Antigravity CLI (`agy`) sessions from `<state_root>/.gemini/antigravity-cli/brain`.

use crate::provider::{ProviderSession, SessionQuery};
use crate::session_util::{clean_title, finalize_sessions, matches_directory, mtime_utc};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use toly_core::SessionId;

/// Directory under `state_root` (`FakeHome`) containing `agy` conversation brains.
const BRAIN_DIR: &str = ".gemini/antigravity-cli/brain";
/// Compact transcript log inside each brain directory.
const TRANSCRIPT_REL: &str = ".system_generated/logs/transcript.jsonl";
/// Maximum lines scanned in `transcript.jsonl` to find the opening `USER_INPUT`.
const MAX_SCAN_LINES: usize = 20;

#[derive(Deserialize)]
struct TranscriptRecord {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    content: Option<String>,
}

/// Lists `agy` sessions stored under `<state_root>/.gemini/antigravity-cli/brain/`.
pub(super) fn list_sessions(query: &SessionQuery<'_>) -> Vec<ProviderSession> {
    if query.limit == 0 {
        return Vec::new();
    }
    let brain_root = query.profile.state_root().join(BRAIN_DIR);
    let Ok(entries) = fs::read_dir(&brain_root) else {
        return Vec::new();
    };

    let mut sessions = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(id_raw) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(id) = SessionId::parse(id_raw) else {
            continue;
        };
        let transcript = dir.join(TRANSCRIPT_REL);
        if !transcript.is_file() {
            continue;
        }
        if let Some(session) = read_brain_session(id, &transcript)
            && matches_directory(session.directory.as_deref(), query.directory)
        {
            sessions.push(session);
        }
    }

    finalize_sessions(sessions, query.limit)
}

fn read_brain_session(id: SessionId, transcript: &Path) -> Option<ProviderSession> {
    let file = fs::File::open(transcript).ok()?;
    let mut title: Option<String> = None;
    let mut updated_at: Option<DateTime<Utc>> = None;

    for line in BufReader::new(file)
        .lines()
        .take(MAX_SCAN_LINES)
        .map_while(Result::ok)
    {
        let Ok(rec) = serde_json::from_str::<TranscriptRecord>(&line) else {
            continue;
        };
        if let Some(ts) = rec.created_at.as_deref()
            && let Ok(dt) = DateTime::parse_from_rfc3339(ts)
        {
            updated_at = Some(dt.with_timezone(&Utc));
        }
        if title.is_none()
            && rec.kind.as_deref() == Some("USER_INPUT")
            && let Some(raw) = rec.content.as_deref()
        {
            title = clean_title(extract_user_request(raw));
        }
        if title.is_some() && updated_at.is_some() {
            break;
        }
    }

    let file_ts = mtime_utc(transcript);
    let updated_at = if file_ts > DateTime::<Utc>::UNIX_EPOCH {
        file_ts
    } else {
        updated_at.unwrap_or(file_ts)
    };
    Some(ProviderSession {
        id,
        title,
        directory: None,
        updated_at,
        in_use: false,
    })
}

fn extract_user_request(raw: &str) -> &str {
    const START: &str = "<USER_REQUEST>";
    const END: &str = "</USER_REQUEST>";
    if let Some(after) = raw.find(START).map(|idx| &raw[idx + START.len()..])
        && let Some(end) = after.find(END)
    {
        return after[..end].trim();
    }
    raw
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation::{IsolationStrategy, ProfileEnvironment};
    use crate::session_util::TestCaller;
    use tempfile::TempDir;

    #[test]
    fn reads_agy_transcript_sessions() {
        let dir = TempDir::new().expect("tempdir");
        let profile_dir = dir.path().join("agy-work");
        let env = ProfileEnvironment::new(
            profile_dir,
            IsolationStrategy::FakeHome {
                shared_links: Vec::new(),
            },
        );
        let logs = env
            .state_root()
            .join(BRAIN_DIR)
            .join("fadf08ab-de3a-4f14-bb6f-dd741dbc1d99")
            .join(".system_generated/logs");
        fs::create_dir_all(&logs).expect("logs");
        fs::write(
            logs.join("transcript.jsonl"),
            "{\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-01T21:00:00Z\",\"content\":\"<USER_REQUEST>\\nBuild session picker\\n</USER_REQUEST>\"}\n",
        )
        .expect("write transcript");

        let listed = list_sessions(&SessionQuery {
            executable: Path::new("agy"),
            profile: &env,
            directory: Some(Path::new("/repo/current")),
            limit: 10,
            caller: &TestCaller,
        });
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title.as_deref(), Some("Build session picker"));
        assert_eq!(
            listed[0].id.as_str(),
            "fadf08ab-de3a-4f14-bb6f-dd741dbc1d99"
        );
    }
}
