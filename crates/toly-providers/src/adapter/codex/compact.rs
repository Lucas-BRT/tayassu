//! External Codex session compaction via the App-Server JSON-RPC protocol.

use crate::ProviderError;
use crate::process::Caller;
use crate::provider::{CompactionOutcome, CompactionRequest};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use toly_core::SessionId;

/// Overall deadline for triggering and completing an external compaction RPC.
const COMPACTION_DEADLINE: Duration = Duration::from_secs(20);
/// Per-read socket poll timeout so cancellation checks stay responsive.
const SOCKET_READ_POLL: Duration = Duration::from_millis(200);
const INIT_ID: u64 = 1;
const RESUME_ID: u64 = 2;
const COMPACT_ID: u64 = 3;

/// Triggers `thread/compact/start` against a live Codex control socket.
pub(super) fn compact_over_socket(
    sock_path: &Path,
    session_id: &SessionId,
    caller: &dyn Caller,
) -> Result<CompactionOutcome, ProviderError> {
    let stream = UnixStream::connect(sock_path).map_err(|source| ProviderError::Io {
        path: sock_path.to_path_buf(),
        source,
    })?;
    let _ = stream.set_read_timeout(Some(SOCKET_READ_POLL));
    let _ = stream.set_write_timeout(Some(SOCKET_READ_POLL));
    let mut writer = stream.try_clone().map_err(|source| ProviderError::Io {
        path: sock_path.to_path_buf(),
        source,
    })?;
    let mut reader = BufReader::new(stream);
    run_compact_rpc(
        &mut writer,
        &mut reader,
        sock_path,
        session_id,
        false,
        caller,
    )
}

/// Spawns `codex app-server --listen stdio://`, resumes `session_id`, and triggers compaction.
pub(super) fn compact_via_stdio(
    request: &CompactionRequest<'_>,
) -> Result<CompactionOutcome, ProviderError> {
    let mut cmd = Command::new(request.executable);
    cmd.args(["app-server", "--listen", "stdio://"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    request.profile.apply_to_command(&mut cmd);
    let mut child = cmd.spawn().map_err(|source| ProviderError::Io {
        path: request.executable.to_path_buf(),
        source,
    })?;
    let result = (|| {
        let mut stdin = child.stdin.take().ok_or_else(|| ProviderError::Io {
            path: request.executable.to_path_buf(),
            source: io::Error::other("codex app-server stdin unavailable"),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| ProviderError::Io {
            path: request.executable.to_path_buf(),
            source: io::Error::other("codex app-server stdout unavailable"),
        })?;
        let mut reader = BufReader::new(stdout);
        run_compact_rpc(
            &mut stdin,
            &mut reader,
            request.executable,
            request.session_id,
            true,
            request.caller,
        )
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn run_compact_rpc<W: Write, R: BufRead>(
    writer: &mut W,
    reader: &mut R,
    target_path: &Path,
    session_id: &SessionId,
    resume_first: bool,
    caller: &dyn Caller,
) -> Result<CompactionOutcome, ProviderError> {
    let start = Instant::now();
    send_rpc(
        writer,
        target_path,
        &json!({
            "id": INIT_ID,
            "method": "initialize",
            "params": {"clientInfo": {"name": "toly", "version": env!("CARGO_PKG_VERSION")}},
        }),
    )?;
    let init_resp = read_response_id(reader, target_path, INIT_ID, start, caller)?;
    if init_resp.get("error").is_some() {
        return Ok(CompactionOutcome::NotSupported {
            reason: "Codex app-server rejected initialize request",
        });
    }
    send_rpc(writer, target_path, &json!({"method": "initialized"}))?;

    if resume_first {
        send_rpc(
            writer,
            target_path,
            &json!({
                "id": RESUME_ID,
                "method": "thread/resume",
                "params": {"threadId": session_id.as_str()},
            }),
        )?;
        let resume_resp = read_response_id(reader, target_path, RESUME_ID, start, caller)?;
        if resume_resp.get("error").is_some() {
            return Ok(CompactionOutcome::NotSupported {
                reason: "Codex app-server could not resume target thread",
            });
        }
    }

    send_rpc(
        writer,
        target_path,
        &json!({
            "id": COMPACT_ID,
            "method": "thread/compact/start",
            "params": {"threadId": session_id.as_str()},
        }),
    )?;
    let compact_resp = read_response_id(reader, target_path, COMPACT_ID, start, caller)?;
    if compact_resp.get("error").is_some() {
        return Ok(CompactionOutcome::NotSupported {
            reason: "Codex app-server declined thread/compact/start",
        });
    }

    drain_until_compacted(reader, target_path, start, caller);
    Ok(CompactionOutcome::Triggered)
}

fn send_rpc<W: Write>(writer: &mut W, path: &Path, payload: &Value) -> Result<(), ProviderError> {
    let mut bytes = serde_json::to_vec(payload).map_err(|err| ProviderError::Io {
        path: path.to_path_buf(),
        source: io::Error::other(err.to_string()),
    })?;
    bytes.push(b'\n');
    writer
        .write_all(&bytes)
        .map_err(|source| ProviderError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    writer.flush().map_err(|source| ProviderError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn read_response_id<R: BufRead>(
    reader: &mut R,
    path: &Path,
    expected_id: u64,
    start: Instant,
    caller: &dyn Caller,
) -> Result<Value, ProviderError> {
    let mut line = String::new();
    loop {
        if caller.cancelled() || start.elapsed() >= COMPACTION_DEADLINE {
            return Err(ProviderError::Io {
                path: path.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Codex app-server compaction RPC timed out or cancelled",
                ),
            });
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                return Err(ProviderError::Io {
                    path: path.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Codex app-server closed connection before RPC response",
                    ),
                });
            }
            Ok(_) => {
                if let Ok(value) = serde_json::from_str::<Value>(line.trim())
                    && value.get("id").and_then(Value::as_u64) == Some(expected_id)
                {
                    return Ok(value);
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(source) => {
                return Err(ProviderError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }
}

fn drain_until_compacted<R: BufRead>(
    reader: &mut R,
    _path: &Path,
    start: Instant,
    caller: &dyn Caller,
) {
    let mut line = String::new();
    while !caller.cancelled() && start.elapsed() < COMPACTION_DEADLINE {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let method = value.get("method").and_then(Value::as_str);
                if matches!(
                    method,
                    Some("contextCompacted" | "turn/completed" | "thread/compacted")
                ) {
                    break;
                }
                if method == Some("item/completed")
                    && value["params"]["item"]["type"].as_str() == Some("contextCompaction")
                {
                    break;
                }
            }
        }
    }
}
