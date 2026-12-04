use anyhow::{Context, Result, ensure};
use signal_hook::consts::SIGINT;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use toly_core::{AccountConfig, AccountId, AccountStatus};
use toly_store::{AppConfig, RuntimeState, XdgPaths};

/// Whether this process received `Ctrl-C`.
pub static INTERRUPTS: Interrupts = Interrupts::new();

/// Remembers SIGINT until someone forgets it.
///
/// A terminal delivers `Ctrl-C` to a child and to `toly` alike. The CLI ends either way.
use crate::notice;
use toly_providers::process::Caller;

/// The program as the commands it runs see it: `Ctrl-C` ends them, and their notices
/// are told to the user.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Console;

impl Caller for Console {
    fn cancelled(&self) -> bool {
        INTERRUPTS.pending()
    }

    fn notice(&self, message: &str) {
        notice::tell(message);
    }
}

/// A host that outlives the child forgets the press once it has the terminal back: its
/// interface reads `Ctrl-C` as a key there, so a pending signal is never meant for it.
#[derive(Debug)]
pub struct Interrupts {
    /// Set by the signal handler itself, so that a press that also ended a child is seen
    /// as soon as the child's exit is. A handler on another thread could be late.
    pending: LazyLock<Arc<AtomicBool>>,
}

impl Interrupts {
    pub const fn new() -> Self {
        Self {
            pending: LazyLock::new(Arc::default),
        }
    }

    /// Whether a press is waiting to be acted on.
    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::SeqCst)
    }

    /// Forgets the presses received so far.
    pub fn clear(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }

    /// Forgets the presses received so far and says whether there was any.
    pub fn take(&self) -> bool {
        self.pending.swap(false, Ordering::SeqCst)
    }

    /// Records a press again, after it was set aside with [`Self::take`].
    pub fn record(&self) {
        self.pending.store(true, Ordering::SeqCst);
    }
}

/// Zero-based index of `starttime` after `(comm)` inside `/proc/<pid>/stat` (field 22 overall).
#[cfg(target_os = "linux")]
const PROC_STAT_STARTTIME_INDEX: usize = 19;

/// Records `Ctrl-C` in [`INTERRUPTS`] instead of ending the process.
///
/// If the handler cannot be installed, `Ctrl-C` keeps ending the process.
pub fn install_ctrlc_handler() {
    let _ = signal_hook::flag::register(SIGINT, Arc::clone(&INTERRUPTS.pending));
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
        status.sessions.prune_gone(process_token);
    }
}

/// Returns `true` if any account in `state` has a dead or PID-recycled session entry.
#[must_use]
pub fn any_sessions_stale(state: &RuntimeState) -> bool {
    state
        .statuses
        .iter()
        .any(|status| status.sessions.any_gone(process_token))
}

/// The live `toly run` sessions of one account, which block deleting its data.
pub struct ActiveSessions {
    account_id: AccountId,
    pids: Vec<u32>,
}

impl ActiveSessions {
    /// Prunes dead or PID-recycled sessions of `status` and returns those still live, if any.
    pub fn prune(status: &mut AccountStatus) -> Option<Self> {
        status.sessions.prune_gone(process_token);
        (!status.sessions.pids().is_empty()).then(|| Self {
            account_id: status.account_id.clone(),
            pids: status.sessions.pids().to_vec(),
        })
    }

    /// Returns the live sessions of every account in `state`, configured or not.
    pub fn in_state(state: &mut RuntimeState) -> Vec<Self> {
        state.statuses.iter_mut().filter_map(Self::prune).collect()
    }
}

impl fmt::Display for ActiveSessions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pids: Vec<_> = self.pids.iter().map(u32::to_string).collect();
        write!(
            formatter,
            "account '{}' has {} active session(s) (toly PID {})",
            self.account_id,
            pids.len(),
            pids.join(", ")
        )
    }
}

/// RAII guard tracking an active `toly run` session in `state.json` under an exclusive lock.
pub struct SessionGuard {
    state_file: PathBuf,
    account_id: AccountId,
}

impl SessionGuard {
    /// Records a session for `account`, failing if it is no longer configured.
    ///
    /// `rm` and `uninstall --purge` delete while holding the state lock, so checking
    /// `config.toml` under that lock means a session is either visible to them or refused here.
    pub fn acquire(paths: &XdgPaths, account: &AccountConfig) -> Result<Self> {
        let account_id = account.id.clone();
        let pid = process::id();
        let token = process_token(pid);
        let (_, recorded) = RuntimeState::update_locked(&paths.state_file, |state| {
            // Writes are atomic, so reading needs no `config.lock` (a remover holds it here).
            let configured = AppConfig::load(&paths.config_file)?
                .find_account(&account_id)
                .is_some_and(|current| current.provider == account.provider);
            ensure!(
                configured,
                "account '{account_id}' was removed before the session started"
            );
            state.status_for_mut(&account_id).sessions.add(pid, token);
            Ok(())
        })
        .with_context(|| format!("failed to record active session for '{account_id}'"))?;
        recorded?;
        Ok(Self {
            state_file: paths.state_file.clone(),
            account_id,
        })
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let id = self.account_id.clone();
        let _ = RuntimeState::update_locked(&self.state_file, |state| {
            if let Some(status) = state
                .statuses
                .iter_mut()
                .find(|status| status.account_id == id)
            {
                status.sessions.remove(process::id());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signal_hook::low_level::raise;

    /// `raise` signals the calling thread and returns after the handler did, so anything
    /// the handler leaves to another thread would not be there yet.
    /// Installing the handler is process-wide; nextest runs each test in its own process.
    #[test]
    fn a_press_is_recorded_by_the_time_it_is_delivered() {
        install_ctrlc_handler();

        for round in 0..PRESS_ROUNDS {
            raise(SIGINT).expect("signal this thread");
            assert!(INTERRUPTS.pending(), "round {round}");
            INTERRUPTS.clear();
            assert!(!INTERRUPTS.pending(), "round {round}");
        }
    }

    /// Presses repeated to give a late handler the chance to show.
    const PRESS_ROUNDS: usize = 100;

    #[test]
    fn session_guard_drop_does_not_recreate_removed_status_entry() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let paths = XdgPaths::under(dir.path());
        let id: AccountId = "gone".parse().expect("account id");

        {
            let _guard = SessionGuard {
                state_file: paths.state_file.clone(),
                account_id: id.clone(),
            };
        }

        let state = RuntimeState::load(&paths.state_file).expect("load state");
        assert!(state.status_for(&id).is_none());
    }
}
