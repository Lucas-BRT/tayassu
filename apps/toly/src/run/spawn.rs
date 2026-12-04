use crate::run::session::Console;
use anyhow::{Context, Result, bail};
use std::collections::VecDeque;
use std::env;
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process::{self, Child, Command as ProcessCommand, ExitStatus, Stdio};
use std::thread;
use std::time::Duration;
use toly_core::{AccountConfig, ProviderKind};
use toly_providers::process::run_bounded_output;
use toly_providers::{
    AdapterRegistry, AuthFlow, CredentialTransfer, ENV_HOME, ENV_XDG_CACHE_HOME,
    ENV_XDG_CONFIG_HOME, ENV_XDG_DATA_HOME, ENV_XDG_STATE_HOME, HostDiscovery, HostToken,
    ProfileEnvironment, is_headless,
};
use toly_store::XdgPaths;

/// Fallback non-zero exit code when a child process is terminated by a signal.
pub const SIGNAL_FALLBACK_EXIT_CODE: i32 = 1;

/// Interrupted exit code (`128 + SIGINT`).
pub const SIGINT_EXIT_CODE: i32 = 130;

/// Maximum trailing stderr bytes buffered in memory during `toly run` for passive rate-limit detection.
const MAX_CAPTURED_STDERR_BYTES: usize = 64 * 1024;

/// Maximum trailing stdout bytes buffered in memory for headless staged runs (`spawn_capturing_output`).
const MAX_CAPTURED_STDOUT_BYTES: usize = 256 * 1024;

/// Chunk size in bytes used when forwarding or draining child stdio pipes.
const STREAM_READ_CHUNK_BYTES: usize = 4096;

/// Timeout when asking a host program for a token before starting a provider CLI.
const HOST_TOKEN_QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum bytes accepted as such a token.
const HOST_TOKEN_MAX_BYTES: u64 = 4096;

/// Timeout for exporting credentials from the host during `toly import`.
const CREDENTIAL_EXPORT_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum credential payload accepted from an export.
const CREDENTIAL_EXPORT_MAX_BYTES: u64 = 1024 * 1024;

/// The status a run ended with: the agent's own, so wrappers and scripts can see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct AgentExit {
    code: i32,
}

impl AgentExit {
    /// A run with nothing to report: the agent succeeded, or none was launched.
    pub const SUCCESS: Self = Self { code: 0 };

    /// The exit code of a failed or successful run.
    pub const fn from_code(code: i32) -> Self {
        Self { code }
    }

    /// The exit code.
    pub const fn code(self) -> i32 {
        self.code
    }

    /// Ends the CLI with the agent's status if it failed; destructors do not run.
    pub fn exit_process_if_failed(self) {
        if self != Self::SUCCESS {
            process::exit(self.code);
        }
    }
}

impl From<ExitStatus> for AgentExit {
    /// A process ended by a signal has no code and counts as a plain failure.
    fn from(status: ExitStatus) -> Self {
        Self::from_code(status.code().unwrap_or(SIGNAL_FALLBACK_EXIT_CODE))
    }
}

pub struct RunOutcome {
    pub status: ExitStatus,
    #[allow(dead_code)] // Consumed by upcoming `toly task` stage runner (#55).
    pub captured_stdout: String,
    pub captured_stderr: String,
}

/// Applies host-XDG environment overrides pointing at `home_dir` so host commands invoked from
/// inside an isolated `FakeHome` inspect the real user directories.
pub fn apply_real_host_env(cmd: &mut ProcessCommand, home_dir: &Path) {
    cmd.env(ENV_HOME, home_dir)
        .env(ENV_XDG_CONFIG_HOME, home_dir.join(".config"))
        .env(ENV_XDG_DATA_HOME, home_dir.join(".local/share"))
        .env(ENV_XDG_STATE_HOME, home_dir.join(".local/state"))
        .env(ENV_XDG_CACHE_HOME, home_dir.join(".cache"));
}

/// Moves credentials through a pipe from the export command on the real host to the
/// import command in the isolated profile.
pub fn transfer_credentials(
    provider: ProviderKind,
    transfer: CredentialTransfer,
    binary: &Path,
    profile: &ProfileEnvironment,
    home_dir: &Path,
) -> Result<()> {
    let export = format!("{provider} {}", transfer.export_args.join(" "));
    let import = format!("{provider} {}", transfer.import_args.join(" "));
    let mut export_cmd = ProcessCommand::new(binary);
    export_cmd.args(transfer.export_args);
    apply_real_host_env(&mut export_cmd, home_dir);
    let exported = run_bounded_output(
        &mut export_cmd,
        CREDENTIAL_EXPORT_TIMEOUT,
        CREDENTIAL_EXPORT_MAX_BYTES,
        &export,
        &Console,
    )?;
    if !exported.status.success() {
        bail!("`{export}` exited with {}", exported.status);
    }

    let mut cmd = ProcessCommand::new(binary);
    cmd.args(transfer.import_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    profile.apply_to_command(&mut cmd);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to run `{import}` in the profile"))?;
    child
        .stdin
        .take()
        .with_context(|| format!("{provider} import stdin unavailable"))?
        .write_all(&exported.stdout)
        .with_context(|| format!("failed to pipe credentials into `{import}`"))?;
    let status = child
        .wait()
        .with_context(|| format!("failed waiting on `{import}`"))?;
    if !status.success() {
        bail!("`{import}` exited with {status}");
    }
    Ok(())
}

fn apply_runtime_spawn_env(
    cmd: &mut ProcessCommand,
    account: &AccountConfig,
    profile: &ProfileEnvironment,
    paths: &XdgPaths,
) {
    for (key, value) in paths.host_preservation_env() {
        cmd.env(key, value);
    }
    cmd.env(
        crate::integrations::statusline::ENV_SESSION_STARTED_AT,
        chrono::Utc::now().to_rfc3339(),
    );
    if !account.isolates_tools()
        && let Some(token) = AdapterRegistry
            .adapter_for(account.provider)
            .auth_flow()
            .and_then(AuthFlow::host_token)
        && token
            .unless_set
            .iter()
            .all(|name| env::var_os(name).is_none_or(|value| value.is_empty()))
        && let Some(value) = query_host_token(token, &paths.home_dir)
    {
        cmd.env(token.variable, value);
    }
    profile.apply_to_command(cmd);
}

fn query_host_token(token: HostToken, real_home: &Path) -> Option<String> {
    let program = HostDiscovery.resolve_executable(
        token.program,
        real_home,
        env::var_os("PATH").as_deref(),
    )?;
    let mut cmd = ProcessCommand::new(program);
    cmd.args(token.args);
    apply_real_host_env(&mut cmd, real_home);
    let output = run_bounded_output(
        &mut cmd,
        HOST_TOKEN_QUERY_TIMEOUT,
        HOST_TOKEN_MAX_BYTES,
        token.program,
        &Console,
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let token = String::from_utf8(output.stdout).ok()?;
    let trimmed = token.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn spawn_interactive(
    account: &AccountConfig,
    executable: &Path,
    profile: &ProfileEnvironment,
    paths: &XdgPaths,
    args: &[String],
) -> Result<()> {
    let mut cmd = ProcessCommand::new(executable);
    cmd.args(args);
    apply_runtime_spawn_env(&mut cmd, account, profile, paths);

    let exit_status = cmd.status().with_context(|| {
        format!(
            "failed to spawn '{}' for account '{}'",
            executable.display(),
            account.id
        )
    })?;

    if !exit_status.success() {
        let code = exit_status.code().unwrap_or(SIGNAL_FALLBACK_EXIT_CODE);
        bail!(
            "'{}' (account '{}') exited with status {code}",
            executable.display(),
            account.id
        );
    }
    Ok(())
}

/// How child `stderr` is surfaced to the parent's `stderr` while the agent runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StderrMode {
    /// Forward chunks to `io::stderr()` as they arrive.
    LiveTee,
    /// Buffer the rolling tail silently while the child owns the TTY, replaying it to
    /// `io::stderr()` only after `child.wait()` if the child exits non-zero.
    BufferedOnFailure,
}

impl StderrMode {
    /// Selects live streaming for headless or non-TTY runs, and buffered-on-failure for
    /// interactive TTY sessions where raw-mode terminal output would corrupt the child's UI.
    #[must_use]
    pub fn for_run(provider: ProviderKind, args: &[String]) -> Self {
        Self::from_terminal_and_headless(
            io::stdin().is_terminal(),
            io::stdout().is_terminal(),
            is_headless(provider, args),
        )
    }

    const fn from_terminal_and_headless(
        stdin_is_tty: bool,
        stdout_is_tty: bool,
        headless: bool,
    ) -> Self {
        if stdin_is_tty && stdout_is_tty && !headless {
            Self::BufferedOnFailure
        } else {
            Self::LiveTee
        }
    }
}

/// Spawns the agent CLI with inherited stdin/stdout and captured stderr (retaining a rolling
/// tail of [`MAX_CAPTURED_STDERR_BYTES`] for rate-limit detection even in long sessions).
///
/// Interactive TTY runs buffer stderr silently while the child owns the terminal and replay
/// the captured tail only after exit on failure; headless and non-TTY runs stream live.
pub fn spawn_capturing_stderr(
    account: &AccountConfig,
    executable: &Path,
    profile: &ProfileEnvironment,
    paths: &XdgPaths,
    args: &[String],
) -> Result<RunOutcome> {
    spawn_with_pipes(account, executable, profile, paths, args, false)
}

/// Spawns the agent CLI with inherited stdin and captured stdout + stderr (retaining rolling
/// tails of [`MAX_CAPTURED_STDOUT_BYTES`] and [`MAX_CAPTURED_STDERR_BYTES`]) for headless stages.
#[allow(dead_code)] // Consumed by upcoming `toly task` stage runner (#55).
pub fn spawn_capturing_output(
    account: &AccountConfig,
    executable: &Path,
    profile: &ProfileEnvironment,
    paths: &XdgPaths,
    args: &[String],
) -> Result<RunOutcome> {
    spawn_with_pipes(account, executable, profile, paths, args, true)
}

fn spawn_with_pipes(
    account: &AccountConfig,
    executable: &Path,
    profile: &ProfileEnvironment,
    paths: &XdgPaths,
    args: &[String],
    capture_stdout: bool,
) -> Result<RunOutcome> {
    let mode = StderrMode::for_run(account.provider, args);
    let mut cmd = ProcessCommand::new(executable);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(if capture_stdout {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stderr(Stdio::piped());
    apply_runtime_spawn_env(&mut cmd, account, profile, paths);

    let child = cmd.spawn().with_context(|| {
        format!(
            "failed to spawn '{}' for account '{}'",
            executable.display(),
            account.id
        )
    })?;
    let mut stderr = io::stderr();
    collect_output_until_exit(child, executable, mode, &mut stderr)
}

/// Waits for `child`, capturing rolling tails of piped stdout (when piped) and stderr, and either
/// streaming stderr live or replaying it to `sink` after exit when the child fails.
fn collect_output_until_exit<W: Write + Send>(
    mut child: Child,
    executable: &Path,
    mode: StderrMode,
    sink: &mut W,
) -> Result<RunOutcome> {
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take().context("child stderr unavailable")?;
    let (status, captured_stdout, captured_stderr) = thread::scope(|scope| {
        let live_sink = matches!(mode, StderrMode::LiveTee).then_some(&mut *sink);
        let stderr_handle =
            scope.spawn(move || drain_stream(stderr_pipe, live_sink, MAX_CAPTURED_STDERR_BYTES));
        let stdout_handle = stdout_pipe.map(|pipe| {
            scope.spawn(move || drain_stream::<_, io::Sink>(pipe, None, MAX_CAPTURED_STDOUT_BYTES))
        });

        let status = child
            .wait()
            .with_context(|| format!("failed waiting on '{}'", executable.display()));
        let captured_stderr = stderr_handle.join().unwrap_or_default();
        let captured_stdout = stdout_handle
            .map(|handle| handle.join().unwrap_or_default())
            .unwrap_or_default();
        (status, captured_stdout, captured_stderr)
    });
    let status = status?;

    if mode == StderrMode::BufferedOnFailure && !status.success() && !captured_stderr.is_empty() {
        let _ = sink.write_all(captured_stderr.as_bytes());
        if !captured_stderr.ends_with('\n') {
            let _ = sink.write_all(b"\n");
        }
        let _ = sink.flush();
    }

    Ok(RunOutcome {
        status,
        captured_stdout,
        captured_stderr,
    })
}

fn drain_stream<R: Read, W: Write>(
    mut pipe: R,
    mut live_sink: Option<&mut W>,
    cap: usize,
) -> String {
    let mut ring = VecDeque::with_capacity(cap.min(16 * 1024));
    let mut buf = [0u8; STREAM_READ_CHUNK_BYTES];
    while let Ok(read_bytes) = pipe.read(&mut buf) {
        if read_bytes == 0 {
            break;
        }
        let chunk = &buf[..read_bytes];
        if let Some(out) = live_sink.as_deref_mut() {
            let _ = out.write_all(chunk);
            let _ = out.flush();
        }
        append_rolling_tail(&mut ring, chunk, cap);
    }
    decode_rolling_utf8(ring)
}

fn append_rolling_tail(ring: &mut VecDeque<u8>, chunk: &[u8], cap: usize) {
    if chunk.len() >= cap {
        ring.clear();
        ring.extend(&chunk[chunk.len() - cap..]);
        return;
    }
    let overflow = (ring.len() + chunk.len()).saturating_sub(cap);
    for _ in 0..overflow {
        ring.pop_front();
    }
    ring.extend(chunk);
}

fn decode_rolling_utf8(ring: VecDeque<u8>) -> String {
    let bytes = Vec::from(ring);
    // Drop up to 3 leading continuation bytes if truncation split a multi-byte UTF-8 scalar.
    let start = (0..bytes.len().min(4))
        .find(|&idx| (bytes[idx] & 0b1100_0000) != 0b1000_0000)
        .unwrap_or(0);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_tail_retains_latest_bytes_and_valid_utf8_boundary() {
        const CAP: usize = 32;
        let mut ring = VecDeque::new();
        append_rolling_tail(&mut ring, &"x".repeat(100).into_bytes(), CAP);
        append_rolling_tail(&mut ring, " — 429 rate limit".as_bytes(), CAP);
        let decoded = decode_rolling_utf8(ring);
        assert!(decoded.ends_with("— 429 rate limit"), "{decoded}");
    }

    #[test]
    fn stderr_mode_buffers_only_for_interactive_tty_runs() {
        assert_eq!(
            StderrMode::from_terminal_and_headless(true, true, false),
            StderrMode::BufferedOnFailure
        );
        assert_eq!(
            StderrMode::from_terminal_and_headless(true, true, true),
            StderrMode::LiveTee
        );
        assert_eq!(
            StderrMode::from_terminal_and_headless(false, true, false),
            StderrMode::LiveTee
        );
        assert_eq!(
            StderrMode::from_terminal_and_headless(true, false, false),
            StderrMode::LiveTee
        );
        assert_eq!(
            StderrMode::from_terminal_and_headless(false, false, true),
            StderrMode::LiveTee
        );
    }

    #[cfg(unix)]
    fn spawn_sh(script: &str) -> Child {
        spawn_sh_with_stdout(script, Stdio::null())
    }

    fn spawn_sh_with_stdout(script: &str, stdout: Stdio) -> Child {
        ProcessCommand::new("sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh")
    }

    #[cfg(unix)]
    #[test]
    fn buffered_mode_suppresses_stderr_on_zero_exit_while_capturing_tail() {
        let child = spawn_sh("printf '{\"stage\":\"pid_publish\"}\\n' >&2; exit 0");
        let mut sink = Vec::new();
        let outcome = collect_output_until_exit(
            child,
            Path::new("sh"),
            StderrMode::BufferedOnFailure,
            &mut sink,
        )
        .expect("collect");

        assert!(outcome.status.success());
        assert!(sink.is_empty(), "expected no stderr output, got {sink:?}");
        assert_eq!(outcome.captured_stdout, "");
        assert_eq!(outcome.captured_stderr, "{\"stage\":\"pid_publish\"}\n");
    }

    #[cfg(unix)]
    #[test]
    fn buffered_mode_replays_stderr_on_nonzero_exit_with_trailing_newline() {
        const FAILURE_CODE: i32 = 7;
        let child = spawn_sh(&format!(
            "printf 'startup-json\\nError 429: limit' >&2; exit {FAILURE_CODE}"
        ));
        let mut sink = Vec::new();
        let outcome = collect_output_until_exit(
            child,
            Path::new("sh"),
            StderrMode::BufferedOnFailure,
            &mut sink,
        )
        .expect("collect");

        assert_eq!(outcome.status.code(), Some(FAILURE_CODE));
        assert_eq!(
            String::from_utf8_lossy(&sink),
            "startup-json\nError 429: limit\n"
        );
        assert_eq!(outcome.captured_stderr, "startup-json\nError 429: limit");
    }

    #[cfg(unix)]
    #[test]
    fn live_tee_forwards_stderr_on_zero_exit_and_captures_tail() {
        let child = spawn_sh("printf 'live diagnostic\\n' >&2; exit 0");
        let mut sink = Vec::new();
        let outcome =
            collect_output_until_exit(child, Path::new("sh"), StderrMode::LiveTee, &mut sink)
                .expect("collect");

        assert!(outcome.status.success());
        assert_eq!(String::from_utf8_lossy(&sink), "live diagnostic\n");
        assert_eq!(outcome.captured_stderr, "live diagnostic\n");
    }

    #[cfg(unix)]
    #[test]
    fn piped_stdout_captures_bounded_output_alongside_stderr() {
        let child = spawn_sh_with_stdout(
            "printf 'hello stdout\\n'; printf 'hello stderr\\n' >&2; exit 0",
            Stdio::piped(),
        );
        let mut sink = Vec::new();
        let outcome = collect_output_until_exit(
            child,
            Path::new("sh"),
            StderrMode::BufferedOnFailure,
            &mut sink,
        )
        .expect("collect");

        assert!(outcome.status.success());
        assert_eq!(outcome.captured_stdout, "hello stdout\n");
        assert_eq!(outcome.captured_stderr, "hello stderr\n");
    }
}
