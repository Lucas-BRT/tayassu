use crate::session::Console;
use anyhow::{Context, Result, bail, ensure};
use std::collections::VecDeque;
use std::env;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command as ProcessCommand, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use toly_core::{AccountConfig, ProviderKind};
use toly_providers::process::Caller;
use toly_providers::{
    AdapterRegistry, AuthFlow, CredentialTransfer, ENV_HOME, ENV_XDG_CACHE_HOME,
    ENV_XDG_CONFIG_HOME, ENV_XDG_DATA_HOME, ENV_XDG_STATE_HOME, HostDiscovery, HostToken,
    ProfileEnvironment,
};
use toly_store::XdgPaths;

/// Fallback non-zero exit code when a child process is terminated by a signal.
pub const SIGNAL_FALLBACK_EXIT_CODE: i32 = 1;

/// Interrupted exit code (`128 + SIGINT`).
pub const SIGINT_EXIT_CODE: i32 = 130;

/// Maximum trailing stderr bytes buffered in memory during `toly run` for passive rate-limit detection.
const MAX_CAPTURED_STDERR_BYTES: usize = 64 * 1024;

/// Chunk size in bytes used when forwarding child stderr to the user's terminal.
const STDERR_READ_CHUNK_BYTES: usize = 4096;

/// Poll interval while waiting for bounded non-interactive probe commands.
const BOUNDED_POLL_INTERVAL: Duration = Duration::from_millis(25);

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

/// Runs `command` non-interactively with a strict wall-clock `timeout`, `max_bytes` cap per stream,
/// and early cancellation on `SIGINT`.
pub fn run_bounded_output(
    command: &mut ProcessCommand,
    timeout: Duration,
    max_bytes: u64,
    label: &str,
    caller: &dyn Caller,
) -> Result<Output> {
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .with_context(|| format!("failed to start {label}"))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        if caller.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{label} interrupted");
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(BOUNDED_POLL_INTERVAL),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result.with_context(|| format!("failed waiting for {label}"))?;
                bail!("{label} timed out after {}s", timeout.as_secs());
            }
        }
    };

    let mut output = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    for (file, buffer) in [
        (&mut stdout, &mut output.stdout),
        (&mut stderr, &mut output.stderr),
    ] {
        file.rewind()?;
        let size = file.take(max_bytes + 1).read_to_end(buffer)?;
        ensure!(
            size as u64 <= max_bytes,
            "{label} output exceeded {max_bytes}-byte capture limit"
        );
    }
    Ok(output)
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

pub fn prepare_profile(
    account: &AccountConfig,
    paths: &XdgPaths,
    caller: &dyn Caller,
) -> Result<ProfileEnvironment> {
    let adapter = AdapterRegistry.adapter_for(account.provider);
    let profile = adapter.build_environment(account, &paths.profiles_dir);
    let notices = profile
        .prepare(&paths.home_dir)
        .with_context(|| format!("failed to prepare profile for {}", account.id))?;
    for message in &notices {
        caller.notice(message);
    }
    Ok(profile)
}

pub fn account_executable(account: &AccountConfig, home_dir: &Path) -> PathBuf {
    let executable = account.executable();
    HostDiscovery
        .resolve_executable(executable, home_dir, env::var_os("PATH").as_deref())
        .unwrap_or_else(|| PathBuf::from(executable))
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

/// Spawns the agent CLI with inherited stdin/stdout and teed stderr (retaining a rolling tail
/// of [`MAX_CAPTURED_STDERR_BYTES`] for rate-limit detection even in long sessions).
pub fn spawn_capturing_stderr(
    account: &AccountConfig,
    executable: &Path,
    profile: &ProfileEnvironment,
    paths: &XdgPaths,
    args: &[String],
) -> Result<RunOutcome> {
    let mut cmd = ProcessCommand::new(executable);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::piped());
    apply_runtime_spawn_env(&mut cmd, account, profile, paths);

    let child = cmd.spawn().with_context(|| {
        format!(
            "failed to spawn '{}' for account '{}'",
            executable.display(),
            account.id
        )
    })?;
    tee_until_exit(child, executable)
}

/// Waits for `child`, forwarding its stderr and keeping the tail of it.
fn tee_until_exit(mut child: Child, executable: &Path) -> Result<RunOutcome> {
    let mut stderr_pipe = child.stderr.take().context("child stderr unavailable")?;
    let tee_handle = thread::spawn(move || -> String {
        let mut ring = VecDeque::with_capacity(MAX_CAPTURED_STDERR_BYTES.min(16 * 1024));
        let mut buf = [0u8; STDERR_READ_CHUNK_BYTES];
        let mut stderr = io::stderr();
        while let Ok(read_bytes) = stderr_pipe.read(&mut buf) {
            if read_bytes == 0 {
                break;
            }
            let chunk = &buf[..read_bytes];
            let _ = stderr.write_all(chunk);
            let _ = stderr.flush();
            append_rolling_tail(&mut ring, chunk, MAX_CAPTURED_STDERR_BYTES);
        }
        decode_rolling_utf8(ring)
    });

    let status = child
        .wait()
        .with_context(|| format!("failed waiting on '{}'", executable.display()))?;
    let captured_stderr = tee_handle.join().unwrap_or_default();

    Ok(RunOutcome {
        status,
        captured_stderr,
    })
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
}
