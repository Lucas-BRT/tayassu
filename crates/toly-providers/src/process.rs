//! Commands of a CLI run on the program's behalf, and what has to be ready for them.

use crate::{AdapterRegistry, HostDiscovery, ProfileEnvironment, ProviderError};
use std::env;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use toly_core::{AccountConfig, AccountId};

/// Poll interval while waiting for a bounded, non-interactive command.
const BOUNDED_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// What running a command needs from the program around it.
pub trait Caller: Sync {
    /// Whether the user asked to stop, so that a command being waited for is ended.
    fn cancelled(&self) -> bool;

    /// Tells the user something that must not go unnoticed.
    fn notice(&self, message: &str);
}

/// Why a command could not be run to its end.
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    /// The capture of its output failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// It did not start.
    #[error("failed to start {label}")]
    Start {
        label: String,
        #[source]
        source: io::Error,
    },
    /// Its end could not be waited for.
    #[error("failed waiting for {label}")]
    Wait {
        label: String,
        #[source]
        source: io::Error,
    },
    /// The user asked to stop.
    #[error("{label} interrupted")]
    Interrupted { label: String },
    /// It took longer than allowed.
    #[error("{label} timed out after {seconds}s")]
    TimedOut { label: String, seconds: u64 },
    /// It wrote more than allowed.
    #[error("{label} output exceeded {max_bytes}-byte capture limit")]
    TooMuchOutput { label: String, max_bytes: u64 },
}

/// A profile that could not be made ready.
#[derive(Debug, thiserror::Error)]
#[error("failed to prepare profile for {account}")]
pub struct PrepareError {
    account: AccountId,
    #[source]
    source: ProviderError,
}

/// Runs `command` non-interactively with a strict wall-clock `timeout`, `max_bytes` cap per
/// stream, and an early end when `caller` is cancelled.
///
/// # Errors
///
/// Fails if the command cannot be run, does not end in time, writes more than `max_bytes`
/// to a stream, or the caller is cancelled. A command that ends unsuccessfully is not an
/// error.
pub fn run_bounded_output(
    command: &mut Command,
    timeout: Duration,
    max_bytes: u64,
    label: &str,
    caller: &dyn Caller,
) -> Result<Output, ProcessError> {
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .map_err(|source| ProcessError::Start {
            label: label.to_owned(),
            source,
        })?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        if caller.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ProcessError::Interrupted {
                label: label.to_owned(),
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(BOUNDED_POLL_INTERVAL),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result.map_err(|source| ProcessError::Wait {
                    label: label.to_owned(),
                    source,
                })?;
                return Err(ProcessError::TimedOut {
                    label: label.to_owned(),
                    seconds: timeout.as_secs(),
                });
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
        if size as u64 > max_bytes {
            return Err(ProcessError::TooMuchOutput {
                label: label.to_owned(),
                max_bytes,
            });
        }
    }
    Ok(output)
}

/// Builds the profile of `account`, makes it ready to be used and tells `caller` what
/// there is to know about it.
///
/// # Errors
///
/// Fails if the profile cannot be made ready.
pub fn prepare_profile(
    account: &AccountConfig,
    profiles_dir: &Path,
    home_dir: &Path,
    caller: &dyn Caller,
) -> Result<ProfileEnvironment, PrepareError> {
    let adapter = AdapterRegistry.adapter_for(account.provider);
    let profile = adapter.build_environment(account, profiles_dir);
    let notices = profile.prepare(home_dir).map_err(|source| PrepareError {
        account: account.id.clone(),
        source,
    })?;
    for message in &notices {
        caller.notice(message);
    }
    Ok(profile)
}

/// The executable of `account` as found for the user, or its bare name.
#[must_use]
pub fn account_executable(account: &AccountConfig, home_dir: &Path) -> PathBuf {
    let executable = account.executable();
    HostDiscovery
        .resolve_executable(executable, home_dir, env::var_os("PATH").as_deref())
        .unwrap_or_else(|| PathBuf::from(executable))
}
