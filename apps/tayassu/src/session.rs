use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use tayassu_core::AccountId;
use tayassu_store::RuntimeState;

/// Atomic flag set when SIGINT (Ctrl-C) is received, to trigger explicit session cleanup.
pub static RECEIVED_INT: AtomicBool = AtomicBool::new(false);

/// Zero-based index of `starttime` after `(comm)` inside `/proc/<pid>/stat` (field 22 overall).
#[cfg(target_os = "linux")]
const PROC_STAT_STARTTIME_INDEX: usize = 19;

/// Installs a Ctrl-C handler that sets `RECEIVED_INT`.
/// On systems where ctrlc isn't available (e.g. some Windows configs), it gracefully no-ops.
pub fn install_ctrlc_handler() {
    let _ = ctrlc::set_handler(move || {
        RECEIVED_INT.store(true, Ordering::SeqCst);
    });
}

/// Returns an OS start-time token for `pid` when the process is alive, or `None` when exited.
///
/// Using `(pid, starttime)` detects kernel PID recycling so stale sessions are reliably pruned.
#[must_use]
pub fn process_token(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, after_comm) = raw.rsplit_once(')')?;
        after_comm
            .split_whitespace()
            .nth(PROC_STAT_STARTTIME_INDEX)?
            .parse::<u64>()
            .ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fs::metadata("/proc");
        let _ = pid;
        Some(0)
    }
}

/// Prunes dead or PID-recycled sessions across every account in `state`.
pub fn prune_all_sessions(state: &mut RuntimeState) {
    for status in &mut state.statuses {
        status.prune_sessions_with(process_token);
    }
}

/// Returns `true` if any account in `state` has a dead or PID-recycled session entry.
#[must_use]
pub fn any_sessions_stale(state: &RuntimeState) -> bool {
    state
        .statuses
        .iter()
        .any(|status| status.sessions_stale_with(process_token))
}

/// RAII guard tracking an active `tayassu run` session in `state.json` under an exclusive lock.
pub struct SessionGuard {
    state_file: PathBuf,
    account_id: AccountId,
}

impl SessionGuard {
    pub fn acquire(state_file: PathBuf, account_id: AccountId) -> Result<Self> {
        let id = account_id.clone();
        let pid = process::id();
        let token = process_token(pid);
        RuntimeState::update_locked(&state_file, |state| {
            state.status_for_mut(&id).add_session_with_token(pid, token);
        })
        .with_context(|| format!("failed to record active session for '{account_id}'"))?;
        Ok(Self {
            state_file,
            account_id,
        })
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let id = self.account_id.clone();
        let _ = RuntimeState::update_locked(&self.state_file, |state| {
            state.status_for_mut(&id).remove_session(process::id());
        });
    }
}
