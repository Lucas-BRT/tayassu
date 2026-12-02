//! The model a failed `opencode` run used, as its session recorded it.
//!
//! The arguments need not name it: the project configuration, the agent or the session
//! being resumed may choose it. `opencode api model.default` answers with none of those
//! when the agent has a model of its own, so the session is read instead. An export holds
//! the conversation; only the model is taken from it, and nothing of it is kept or logged.
//! Shapes as `OpenCode` 2.4.2 prints them.

use crate::process::run_bounded_output;
use crate::process_scan::scan_profile_activity;
use crate::provider::{FailedRun, ProviderSession, SessionQuery, SessionState};
use crate::session_util::{clean_title, finalize_sessions, matches_directory};
use chrono::DateTime;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use toly_core::{ModelBucket, ProviderKind, SessionId};
use tracing::debug;

/// How many of the newest sessions are looked at.
const NEWEST_SESSIONS: &str = "10";
/// Longest wait for each of the two commands.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Largest list or export read. A longer conversation leaves the model unknown.
const MAX_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;
/// What every session id starts with.
const SESSION_ID_PREFIX: &str = "ses_";
/// How a message that ended in an error says it finished.
const FAILED_FINISH: &str = "error";

#[derive(Deserialize)]
struct Listed {
    id: String,
    #[serde(default)]
    title: Option<String>,
    directory: PathBuf,
    /// Milliseconds since the Unix epoch, as every time here.
    updated: i64,
}

#[derive(Deserialize)]
struct Export {
    messages: Vec<Message>,
}

#[derive(Deserialize)]
struct Message {
    finish: Option<String>,
    time: Option<Time>,
    model: Option<Model>,
}

#[derive(Deserialize)]
struct Time {
    created: i64,
}

#[derive(Deserialize)]
struct Model {
    #[serde(rename = "providerID")]
    provider: String,
    id: String,
}

/// Lists resumable `OpenCode` sessions by invoking `opencode session list --format json`.
pub(super) fn list_sessions(query: &SessionQuery<'_>) -> Vec<ProviderSession> {
    if query.limit == 0 {
        return Vec::new();
    }
    let fetch_limit = if query.directory.is_some() {
        query.limit.saturating_mul(4).max(40)
    } else {
        query.limit
    };
    let limit_arg = fetch_limit.to_string();
    let mut command = Command::new(query.executable);
    command.args(["session", "list", "--format", "json", "-n", &limit_arg]);
    if let Some(dir) = query.directory {
        command.current_dir(dir);
    }
    query.profile.apply_to_command(&mut command);
    let output = match run_bounded_output(
        &mut command,
        TIMEOUT,
        MAX_OUTPUT_BYTES,
        "OpenCode session list",
        query.caller,
    ) {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            debug!(status = %output.status, "OpenCode session list failed");
            return Vec::new();
        }
        Err(err) => {
            debug!(error = %err, "OpenCode session list failed");
            return Vec::new();
        }
    };
    let mut sessions = parse_listed_sessions(&output.stdout, query.directory, query.limit);
    let activity = scan_profile_activity(ProviderKind::Opencode, query.profile, false);
    for session in &mut sessions {
        if activity.explicit_ids.contains(&session.id) {
            session.state = SessionState::Active;
        }
    }
    let mut remaining_unmatched = activity.unmatched_interactive;
    for session in &mut sessions {
        if remaining_unmatched == 0 {
            break;
        }
        if session.state == SessionState::Saved {
            session.state = SessionState::LikelyActive;
            remaining_unmatched -= 1;
        }
    }
    sessions
}

fn parse_listed_sessions(
    stdout: &[u8],
    directory: Option<&Path>,
    limit: usize,
) -> Vec<ProviderSession> {
    let Ok(items) = serde_json::from_slice::<Vec<Listed>>(stdout) else {
        return Vec::new();
    };
    let sessions = items
        .into_iter()
        .filter_map(|item| {
            let id = SessionId::parse(&item.id).ok()?;
            let updated_at = DateTime::from_timestamp_millis(item.updated)?;
            let dir = Some(item.directory);
            if !matches_directory(dir.as_deref(), directory) {
                return None;
            }
            Some(ProviderSession {
                id,
                title: item.title.as_deref().and_then(clean_title),
                directory: dir,
                updated_at,
                state: SessionState::Saved,
            })
        })
        .collect();
    finalize_sessions(sessions, limit)
}

/// The model of the message that failed in `run`. `None` unless exactly one session of
/// its directory changed since it started and that session holds such a message.
pub(super) fn failed_model(run: &FailedRun<'_>) -> Option<ModelBucket> {
    let since = run.started_at.timestamp_millis();
    let list = output(
        run,
        &["session", "list", "--format", "json", "-n", NEWEST_SESSIONS],
    )?;
    let session = only_session_since(&list, run.directory, since)?;
    let export = output(run, &["session", "export", &session])?;
    model_that_failed_since(&export, since)
}

fn output(run: &FailedRun<'_>, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new(run.executable);
    command.args(args).current_dir(run.directory);
    run.profile.apply_to_command(&mut command);
    match run_bounded_output(
        &mut command,
        TIMEOUT,
        MAX_OUTPUT_BYTES,
        "OpenCode session",
        run.caller,
    ) {
        Ok(output) if output.status.success() => Some(output.stdout),
        Ok(output) => {
            debug!(status = %output.status, "OpenCode session command failed");
            None
        }
        Err(error) => {
            debug!(%error, "OpenCode session unavailable");
            None
        }
    }
}

/// With two sessions changed there is no telling which one is of this run.
fn only_session_since(list: &[u8], directory: &Path, since: i64) -> Option<String> {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let directory = real(directory);
    let mut changed = serde_json::from_slice::<Vec<Listed>>(list)
        .ok()?
        .into_iter()
        .filter(|session| session.updated >= since && real(&session.directory) == directory);
    let only = changed.next()?;
    // The id becomes an argument, so it must not read as anything else.
    let is_id = only.id.starts_with(SESSION_ID_PREFIX)
        && only
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    (changed.next().is_none() && is_id).then_some(only.id)
}

fn model_that_failed_since(export: &[u8], since: i64) -> Option<ModelBucket> {
    let export: Export = serde_json::from_slice(export).ok()?;
    let model = export
        .messages
        .into_iter()
        .rev()
        .find(|message| {
            message.finish.as_deref() == Some(FAILED_FINISH)
                && message
                    .time
                    .as_ref()
                    .is_some_and(|time| time.created >= since)
        })?
        .model?;
    format!("{}/{}", model.provider, model.id).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    /// When the run under test started.
    const STARTED: i64 = 1_000;
    /// A time before the run.
    const BEFORE: i64 = STARTED - 1;
    /// A time during the run.
    const DURING: i64 = STARTED + 1;

    fn chosen(sessions: &[(&str, &Path, i64)]) -> Option<String> {
        let list: Vec<_> = sessions
            .iter()
            .map(|(id, directory, updated)| {
                json!({"id": id, "directory": directory, "updated": updated, "title": "t"})
            })
            .collect();
        let here = sessions
            .first()
            .map_or_else(|| Path::new("/"), |(_, directory, _)| *directory);
        only_session_since(&serde_json::to_vec(&list).expect("json"), here, STARTED)
    }

    #[test]
    fn only_the_one_session_of_the_directory_changed_since_the_start_is_chosen() {
        let dir = TempDir::new().expect("temp dir");
        let here = dir.path();
        let elsewhere = here.join("other");

        assert_eq!(
            chosen(&[
                ("ses_mine1", here, DURING),
                ("ses_old", here, BEFORE),
                ("ses_there", &elsewhere, DURING),
            ]),
            Some("ses_mine1".to_owned())
        );
        assert_eq!(
            chosen(&[("ses_a", here, DURING), ("ses_b", here, DURING)]),
            None
        );
        assert_eq!(chosen(&[("ses_old", here, BEFORE)]), None);
        assert_eq!(chosen(&[("--help", here, DURING)]), None);
        assert_eq!(only_session_since(b"not json", here, STARTED), None);
    }

    #[test]
    fn the_model_is_that_of_the_message_that_failed_during_the_run() {
        let message = |finish: &str, created: i64, model: &str| {
            json!({"type": "assistant", "finish": finish, "time": {"created": created},
                   "model": {"providerID": "openrouter", "id": model}})
        };
        let model = |messages: Vec<serde_json::Value>| {
            let export = json!({"info": {}, "messages": messages});
            model_that_failed_since(&serde_json::to_vec(&export).expect("json"), STARTED)
                .map(|bucket| bucket.as_str().to_owned())
        };

        assert_eq!(
            model(vec![
                json!({"type": "user", "text": "hi"}),
                message("error", DURING, "~vendor/latest"),
                json!({"type": "idle"}),
            ]),
            Some("openrouter/~vendor/latest".to_owned())
        );
        assert_eq!(model(vec![message("error", BEFORE, "old")]), None);
        assert_eq!(model(vec![message("stop", DURING, "fine")]), None);
        assert_eq!(model(Vec::new()), None);
    }
}
