//! Asks Claude Code for the plan usage over its stream-json protocol. Only control
//! requests are written: no message is ever sent to a model.

use crate::{UsageError, wait};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use toly_providers::ProfileEnvironment;
use toly_providers::process::Caller;

/// Budget for startup and both requests.
const DEADLINE: Duration = Duration::from_secs(10);
/// Largest accepted line; the first answer lists every command and model.
const MAX_LINE: u64 = 4 * 1024 * 1024;
/// Print mode speaking JSON both ways, keeping no session.
const PROTOCOL_ARGS: [&str; 7] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--no-session-persistence",
];
/// Message types that would mean a model was involved.
const TURN_TYPES: [&str; 3] = ["assistant", "user", "result"];

/// The body of the answer to `get_usage`.
///
/// # Errors
///
/// Fails if the CLI cannot be started, does not answer in time, refuses a request or
/// starts a conversation.
pub(super) fn request_usage(
    executable: &Path,
    profile: &ProfileEnvironment,
    caller: &dyn Caller,
) -> Result<Value, UsageError> {
    let cwd = tempfile::tempdir().map_err(UsageError::step(
        "failed to create isolated Claude probe directory",
    ))?;
    let mut command = Command::new(executable);
    command
        .current_dir(cwd.path())
        .args(PROTOCOL_ARGS)
        .args(super::ISOLATION_ARGS);
    profile.apply_to_command(&mut command);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(UsageError::step("failed to start Claude Code"))?;
    let result = exchange(&mut child, caller);
    // A CLI that already exited cannot be killed.
    let _ = child.kill();
    child
        .wait()
        .map_err(UsageError::step("failed to reap Claude Code"))?;
    result
}

fn exchange(child: &mut std::process::Child, caller: &dyn Caller) -> Result<Value, UsageError> {
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| UsageError::unusable("Claude Code stdin unavailable"))?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| UsageError::unusable("Claude Code stdout unavailable"))?;
    let (sender, receiver) = channel();
    // The thread ends when the child is killed and its output closes.
    std::thread::spawn(move || {
        let mut reader = BufReader::new(output);
        loop {
            let mut line = Vec::new();
            let read = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line);
            if !matches!(read, Ok(count) if count > 0) || sender.send(line).is_err() {
                break;
            }
        }
    });
    let start = Instant::now();
    send(&mut input, "1", &json!({"subtype": "initialize"}))?;
    receive(&receiver, "1", start, caller)?;
    send(
        &mut input,
        "2",
        &json!({"subtype": "get_usage", "skip_behaviors": true}),
    )?;
    receive(&receiver, "2", start, caller)
}

fn send(input: &mut impl Write, id: &str, request: &Value) -> Result<(), UsageError> {
    let line = json!({"type": "control_request", "request_id": id, "request": request});
    writeln!(input, "{line}")?;
    input.flush()?;
    Ok(())
}

/// Waits for the answer to request `id`, passing over unrelated lines.
fn receive(
    lines: &Receiver<Vec<u8>>,
    id: &str,
    start: Instant,
    caller: &dyn Caller,
) -> Result<Value, UsageError> {
    loop {
        let left = DEADLINE.checked_sub(start.elapsed()).ok_or_else(|| {
            UsageError::unusable("Claude Code did not answer before the deadline")
        })?;
        let line =
            wait::receive(lines, left, "Claude usage request", caller)?.map_err(|source| {
                UsageError::NoAnswer {
                    waiting: "Claude Code did not answer",
                    source,
                }
            })?;
        let Ok(mut message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let kind = message["type"].as_str().unwrap_or_default();
        if TURN_TYPES.contains(&kind) {
            return Err(UsageError::unusable(
                "Claude Code started a conversation instead of answering",
            ));
        }
        if kind != "control_response" || message["response"]["request_id"] != id {
            continue;
        }
        if message["response"]["subtype"] != "success" {
            return Err(UsageError::unusable("Claude Code refused a usage request"));
        }
        return Ok(message["response"]["response"].take());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;
    use toly_core::{AccountConfig, ProviderKind};
    use toly_providers::AdapterRegistry;

    /// Runs `request_usage` against a shell script standing for Claude Code.
    fn ask(script: &str) -> Result<Value, UsageError> {
        let dir = TempDir::new().expect("temp dir");
        let fake = dir.path().join("claude");
        fs::write(&fake, format!("#!/bin/sh\n{script}\n")).expect("write fake");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod");
        let account = AccountConfig::new(
            "work".parse().expect("id"),
            ProviderKind::Claude,
            "Work".parse().expect("label"),
        );
        let profile = AdapterRegistry
            .adapter_for(ProviderKind::Claude)
            .build_environment(&account, dir.path());
        request_usage(&fake, &profile, &crate::tests::Silent)
    }

    /// Answers the request on one line with `subtype` and `body`.
    fn reply(id: u8, subtype: &str, body: &str) -> String {
        format!(
            "read -r line\nprintf '%s\\n' '{{\"type\":\"control_response\",\"response\":{{\"subtype\":\"{subtype}\",\"request_id\":\"{id}\",\"response\":{body}}}}}'"
        )
    }

    #[test]
    fn the_usage_answer_is_returned_past_unrelated_lines() {
        let script = format!(
            "echo 'not json'\necho '{{\"type\":\"system\"}}'\n{}\n{}\nsleep 30",
            reply(1, "success", "{}"),
            reply(2, "success", "{\"rate_limits_available\":false}")
        );

        let answer = ask(&script).expect("an answer");

        assert_eq!(answer, json!({"rate_limits_available": false}));
    }

    #[test]
    fn a_refusal_a_conversation_or_an_early_exit_is_an_error() {
        let refused = format!(
            "{}\n{}",
            reply(1, "success", "{}"),
            reply(2, "error", "null")
        );
        assert!(ask(&refused).is_err());
        assert!(ask("read -r line\necho '{\"type\":\"result\"}'\nsleep 30").is_err());
        assert!(ask("exit 1").is_err());
    }

    #[test]
    fn only_control_requests_are_written() {
        let dir = TempDir::new().expect("temp dir");
        let seen = dir.path().join("seen");
        let record = |id| {
            reply(id, "success", "{}").replace(
                "read -r line\n",
                &format!("read -r line\necho \"$line\" >> {}\n", seen.display()),
            )
        };
        ask(&format!("{}\n{}", record(1), record(2))).expect("answers");

        let written = fs::read_to_string(seen).expect("requests");
        assert_eq!(written.lines().count(), 2);
        for line in written.lines() {
            let request: Value = serde_json::from_str(line).expect("json");
            assert_eq!(request["type"], "control_request");
        }
    }
}
