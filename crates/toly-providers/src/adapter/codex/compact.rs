//! External Codex session compaction via app-server JSON-RPC.

use crate::ProviderError;
use crate::process::Caller;
use crate::provider::{CompactionOutcome, CompactionRequest};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};
use toly_core::SessionId;
use tungstenite::{Error as WebSocketError, Message, WebSocket};

/// Overall deadline for triggering and completing an external compaction RPC.
const COMPACTION_DEADLINE: Duration = Duration::from_secs(20);
/// Per-read socket poll timeout so cancellation checks stay responsive.
const SOCKET_READ_POLL: Duration = Duration::from_millis(200);
/// HTTP upgrade URI for the already-connected Unix stream.
const CONTROL_SOCKET_URI: &str = "ws://localhost/";
const INIT_ID: u64 = 1;
const RESUME_ID: u64 = 2;
const COMPACT_ID: u64 = 3;

/// Triggers `thread/compact/start` against a live Codex control socket.
pub(super) fn compact_over_socket(
    sock_path: &Path,
    session_id: &SessionId,
    caller: &dyn Caller,
) -> Result<CompactionOutcome, ProviderError> {
    let stream = UnixStream::connect(sock_path).map_err(|source| io_error(sock_path, source))?;
    stream
        .set_read_timeout(Some(SOCKET_READ_POLL))
        .and_then(|()| stream.set_write_timeout(Some(SOCKET_READ_POLL)))
        .map_err(|source| io_error(sock_path, source))?;
    let (socket, _) = tungstenite::client(CONTROL_SOCKET_URI, stream)
        .map_err(|err| io_error(sock_path, io::Error::other(err)))?;
    Rpc::new(Transport::Socket(Box::new(socket)), sock_path, caller).compact(session_id, false)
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
    let mut child = cmd
        .spawn()
        .map_err(|source| io_error(request.executable, source))?;
    thread::scope(|scope| {
        let result = (|| {
            let mut stdin = child.stdin.take().ok_or_else(|| {
                io_error(
                    request.executable,
                    io::Error::other("Codex app-server stdin unavailable"),
                )
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                io_error(
                    request.executable,
                    io::Error::other("Codex app-server stdout unavailable"),
                )
            })?;
            let (send, reader) = mpsc::sync_channel(0);
            scope.spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    if send.send(line).is_err() {
                        break;
                    }
                }
            });
            Rpc::new(
                Transport::Stdio {
                    reader,
                    writer: &mut stdin,
                },
                request.executable,
                request.caller,
            )
            .compact(request.session_id, true)
        })();
        let _ = child.kill();
        let _ = child.wait();
        result
    })
}

enum Transport<'a> {
    Socket(Box<WebSocket<UnixStream>>),
    Stdio {
        reader: Receiver<io::Result<String>>,
        writer: &'a mut dyn Write,
    },
}

impl Transport<'_> {
    fn send(&mut self, value: &Value) -> io::Result<()> {
        let text = value.to_string();
        match self {
            Self::Socket(socket) => socket
                .send(Message::Text(text.into()))
                .map_err(websocket_error),
            Self::Stdio { writer, .. } => {
                writeln!(writer, "{text}")?;
                writer.flush()
            }
        }
    }

    fn read(&mut self) -> io::Result<Option<Value>> {
        match self {
            Self::Socket(socket) => match socket.read().map_err(websocket_error)? {
                Message::Text(text) => Ok(serde_json::from_str(text.as_str()).ok()),
                Message::Close(_) => Err(closed_connection()),
                _ => Ok(None),
            },
            Self::Stdio { reader, .. } => match reader.recv_timeout(SOCKET_READ_POLL) {
                Ok(line) => Ok(serde_json::from_str(&line?).ok()),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(closed_connection()),
            },
        }
    }
}

struct Rpc<'a> {
    transport: Transport<'a>,
    path: &'a Path,
    caller: &'a dyn Caller,
    started: Instant,
}

impl<'a> Rpc<'a> {
    fn new(transport: Transport<'a>, path: &'a Path, caller: &'a dyn Caller) -> Self {
        Self {
            transport,
            path,
            caller,
            started: Instant::now(),
        }
    }

    fn compact(
        mut self,
        session_id: &SessionId,
        resume_first: bool,
    ) -> Result<CompactionOutcome, ProviderError> {
        self.send(&json!({
            "id": INIT_ID,
            "method": "initialize",
            "params": {"clientInfo": {"name": "toly", "version": env!("CARGO_PKG_VERSION")}},
        }))?;
        if self
            .wait_for(|event| response_id(event) == Some(INIT_ID))?
            .get("error")
            .is_some()
        {
            return Ok(CompactionOutcome::NotSupported {
                reason: "Codex app-server rejected initialize request",
            });
        }
        self.send(&json!({"method": "initialized"}))?;

        if resume_first {
            self.send(&json!({
                "id": RESUME_ID,
                "method": "thread/resume",
                "params": {"threadId": session_id.as_str()},
            }))?;
            if self
                .wait_for(|event| response_id(event) == Some(RESUME_ID))?
                .get("error")
                .is_some()
            {
                return Ok(CompactionOutcome::NotSupported {
                    reason: "Codex app-server could not resume target thread",
                });
            }
        }

        self.send(&json!({
            "id": COMPACT_ID,
            "method": "thread/compact/start",
            "params": {"threadId": session_id.as_str()},
        }))?;
        let mut completed = false;
        let response = self.wait_for(|event| {
            completed |= confirms_compaction(event, session_id);
            response_id(event) == Some(COMPACT_ID)
        })?;
        if response.get("error").is_some() {
            return Ok(CompactionOutcome::NotSupported {
                reason: "Codex app-server declined thread/compact/start",
            });
        }
        if !completed {
            self.wait_for(|event| confirms_compaction(event, session_id))?;
        }
        Ok(CompactionOutcome::Triggered)
    }

    fn send(&mut self, value: &Value) -> Result<(), ProviderError> {
        self.transport
            .send(value)
            .map_err(|source| io_error(self.path, source))
    }

    fn wait_for(
        &mut self,
        mut matches: impl FnMut(&Value) -> bool,
    ) -> Result<Value, ProviderError> {
        while !self.caller.cancelled() && self.started.elapsed() < COMPACTION_DEADLINE {
            match self.transport.read() {
                Ok(Some(value)) if matches(&value) => return Ok(value),
                Ok(_) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(source) => return Err(io_error(self.path, source)),
            }
        }
        Err(io_error(
            self.path,
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Codex app-server compaction RPC timed out or cancelled",
            ),
        ))
    }
}

fn confirms_compaction(event: &Value, session_id: &SessionId) -> bool {
    let params = &event["params"];
    params["threadId"].as_str() == Some(session_id.as_str())
        && match event["method"].as_str() {
            Some("thread/compacted") => true,
            Some("item/completed") => params["item"]["type"].as_str() == Some("contextCompaction"),
            _ => false,
        }
}

#[cfg(test)]
#[test]
fn only_a_compaction_event_for_the_target_thread_confirms_success() {
    let session_id = SessionId::parse("ses-123").expect("session ID");
    let wrong_thread = json!({"method": "thread/compacted", "params": {"threadId": "ses-456"}});
    let ordinary_turn = json!({"method": "turn/completed", "params": {"threadId": "ses-123"}});
    let compacted = json!({"method": "thread/compacted", "params": {"threadId": "ses-123"}});
    assert!(!confirms_compaction(&wrong_thread, &session_id));
    assert!(!confirms_compaction(&ordinary_turn, &session_id));
    assert!(confirms_compaction(&compacted, &session_id));
}

fn response_id(event: &Value) -> Option<u64> {
    event["id"].as_u64()
}

fn websocket_error(error: WebSocketError) -> io::Error {
    match error {
        WebSocketError::Io(source) => source,
        other => io::Error::other(other),
    }
}

fn closed_connection() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "Codex app-server closed connection before expected RPC message",
    )
}

fn io_error(path: &Path, source: io::Error) -> ProviderError {
    ProviderError::Io {
        path: path.to_path_buf(),
        source,
    }
}
