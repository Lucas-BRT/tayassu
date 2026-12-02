//! Reading saved GitHub Copilot CLI sessions from `<COPILOT_HOME>/session-state`.

use crate::process_scan::scan_profile_activity;
use crate::provider::{ProviderSession, SessionQuery, SessionState};
use crate::session_util::{clean_title, finalize_sessions, matches_directory, mtime_utc};
use chrono::{DateTime, Utc};
use std::fs;
use std::path::{Path, PathBuf};
use toly_core::{ProviderKind, SessionId};

/// Directory inside `COPILOT_HOME` holding one subdirectory per session.
const SESSION_STATE_DIR: &str = "session-state";
/// YAML metadata file inside each session directory.
const WORKSPACE_FILE: &str = "workspace.yaml";

/// Lists Copilot CLI sessions from `<state_root>/session-state/*/workspace.yaml`.
pub(super) fn list_sessions(query: &SessionQuery<'_>) -> Vec<ProviderSession> {
    if query.limit == 0 {
        return Vec::new();
    }
    let root = query.profile.state_root().join(SESSION_STATE_DIR);
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };

    let activity = scan_profile_activity(ProviderKind::Copilot, query.profile, true);
    let mut sessions = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let workspace = dir.join(WORKSPACE_FILE);
        if !workspace.is_file() {
            continue;
        }
        if let Some(mut session) = parse_workspace_yaml(&dir, &workspace)
            && matches_directory(session.directory.as_deref(), query.directory)
        {
            let needle = session.id.as_str();
            if activity.explicit_ids.contains(&session.id)
                || activity
                    .open_fds
                    .iter()
                    .any(|p| p.to_string_lossy().contains(needle))
            {
                session.state = SessionState::Active;
            }
            sessions.push(session);
        }
    }

    finalize_sessions(sessions, query.limit)
}

fn parse_workspace_yaml(session_dir: &Path, workspace_path: &Path) -> Option<ProviderSession> {
    let raw = fs::read_to_string(workspace_path).ok()?;
    let mut id = session_dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| SessionId::parse(name).ok());
    let mut cwd: Option<PathBuf> = None;
    let mut summary: Option<String> = None;
    let mut name: Option<String> = None;
    let mut updated_at: Option<DateTime<Utc>> = None;

    for line in raw.lines() {
        let Some((key, raw_val)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = unquote_yaml(raw_val.trim());
        match key {
            "id" if !val.is_empty() => {
                if let Ok(parsed) = SessionId::parse(val) {
                    id = Some(parsed);
                }
            }
            "cwd" if !val.is_empty() => cwd = Some(PathBuf::from(val)),
            "summary" => summary = clean_title(val),
            "name" => name = clean_title(val),
            "updated_at" => {
                if let Ok(dt) = DateTime::parse_from_rfc3339(val) {
                    updated_at = Some(dt.with_timezone(&Utc));
                }
            }
            _ => {}
        }
    }

    Some(ProviderSession {
        id: id?,
        title: name.or(summary),
        directory: cwd,
        updated_at: updated_at.unwrap_or_else(|| mtime_utc(workspace_path)),
        state: SessionState::Saved,
    })
}

fn unquote_yaml(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation::{IsolationStrategy, ProfileEnvironment};
    use crate::session_util::TestCaller;
    use tempfile::TempDir;

    #[test]
    fn reads_copilot_workspace_yaml_and_filters_by_directory() {
        let dir = TempDir::new().expect("tempdir");
        let state = dir.path();
        let s1 = state.join("session-state/d5289393-8331-4e5f-a03c-615b5ebbb0f4");
        let s2 = state.join("session-state/e5289393-8331-4e5f-a03c-615b5ebbb0f5");
        fs::create_dir_all(&s1).expect("s1");
        fs::create_dir_all(&s2).expect("s2");

        fs::write(
            s1.join(WORKSPACE_FILE),
            "id: d5289393-8331-4e5f-a03c-615b5ebbb0f4\ncwd: /repo/one\nsummary: \"Refactor router\"\nupdated_at: 2026-11-27T20:20:49.477Z\n",
        )
        .expect("write s1");
        fs::write(
            s2.join(WORKSPACE_FILE),
            "id: e5289393-8331-4e5f-a03c-615b5ebbb0f5\ncwd: /repo/two\nname: Fix bug\nupdated_at: 2026-11-28T10:00:00Z\n",
        )
        .expect("write s2");

        let profile = ProfileEnvironment::new(
            state.to_path_buf(),
            IsolationStrategy::NativeEnvVar {
                var_name: "COPILOT_HOME",
            },
        );
        let all = list_sessions(&SessionQuery {
            executable: Path::new("copilot"),
            profile: &profile,
            directory: None,
            limit: 10,
            caller: &TestCaller,
        });
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title.as_deref(), Some("Fix bug"));
        assert_eq!(all[1].title.as_deref(), Some("Refactor router"));

        let filtered = list_sessions(&SessionQuery {
            executable: Path::new("copilot"),
            profile: &profile,
            directory: Some(Path::new("/repo/one")),
            limit: 10,
            caller: &TestCaller,
        });
        assert_eq!(filtered.len(), 1);
        assert_eq!(
            filtered[0].id.as_str(),
            "d5289393-8331-4e5f-a03c-615b5ebbb0f4"
        );
    }
}
