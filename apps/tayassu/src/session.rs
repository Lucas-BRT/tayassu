use anyhow::{Context, Result, ensure};
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use tayassu_core::{AccountConfig, AccountId, AccountStatus};
use tayassu_store::{AppConfig, RuntimeState, XdgPaths};

/// The `Ctrl-C` presses received by this process.
pub static INTERRUPTS: Interrupts = Interrupts::new();

/// Counts SIGINT, telling apart the presses that arrived while a child had the terminal.
///
/// A terminal delivers `Ctrl-C` to the child and to `tayassu` alike. The CLI ends either
/// way, but a host that outlives the child must not take that press as meant for itself.
#[derive(Debug)]
pub struct Interrupts {
    pending: AtomicUsize,
    during_children: AtomicUsize,
}

impl Interrupts {
    pub const fn new() -> Self {
        Self {
            pending: AtomicUsize::new(0),
            during_children: AtomicUsize::new(0),
        }
    }

    /// Records one press.
    pub fn raise(&self) {
        self.pending.fetch_add(1, Ordering::SeqCst);
    }

    /// Whether any press is waiting to be acted on.
    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::SeqCst) > 0
    }

    /// Runs `child`, attributing to it the presses that arrive meanwhile. They stay pending.
    pub fn during_child<T>(&self, child: impl FnOnce() -> T) -> T {
        let before = self.pending.load(Ordering::SeqCst);
        let result = child();
        let arrived = self.pending.load(Ordering::SeqCst).saturating_sub(before);
        self.during_children.fetch_add(arrived, Ordering::SeqCst);
        result
    }

    /// Forgets the pending presses if every one of them arrived while a child was running.
    ///
    /// A single press from any other moment keeps them all pending. For a host to call
    /// once control returns to it.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "for the TUI run flow, delivery 6 of issue #62")
    )]
    pub fn dismiss_child_interrupts(&self) {
        let from_children = self.during_children.swap(0, Ordering::SeqCst);
        // Fails, keeping the presses, when the total includes any other one.
        let _ = self
            .pending
            .compare_exchange(from_children, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// Zero-based index of `starttime` after `(comm)` inside `/proc/<pid>/stat` (field 22 overall).
#[cfg(target_os = "linux")]
const PROC_STAT_STARTTIME_INDEX: usize = 19;

/// Installs a Ctrl-C handler that records presses in [`INTERRUPTS`].
/// On systems where ctrlc isn't available (e.g. some Windows configs), it gracefully no-ops.
pub fn install_ctrlc_handler() {
    let _ = ctrlc::set_handler(|| INTERRUPTS.raise());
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

/// The live `tayassu run` sessions of one account, which block deleting its data.
pub struct ActiveSessions {
    account_id: AccountId,
    pids: Vec<u32>,
}

impl ActiveSessions {
    /// Prunes dead or PID-recycled sessions of `status` and returns those still live, if any.
    pub fn prune(status: &mut AccountStatus) -> Option<Self> {
        status.prune_sessions_with(process_token);
        (!status.session_pids.is_empty()).then(|| Self {
            account_id: status.account_id.clone(),
            pids: status.session_pids.clone(),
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
            "account '{}' has {} active session(s) (tayassu PID {})",
            self.account_id,
            pids.len(),
            pids.join(", ")
        )
    }
}

/// RAII guard tracking an active `tayassu run` session in `state.json` under an exclusive lock.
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
            state
                .status_for_mut(&account_id)
                .add_session_with_token(pid, token);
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
            state.status_for_mut(&id).remove_session(process::id());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_during_a_child_stay_pending_until_dismissed() {
        let interrupts = Interrupts::new();

        interrupts.during_child(|| {
            interrupts.raise();
            interrupts.raise();
        });

        assert!(interrupts.pending());
        interrupts.dismiss_child_interrupts();
        assert!(!interrupts.pending());
    }

    #[test]
    fn a_press_outside_any_child_cannot_be_dismissed() {
        for press_before in [true, false] {
            let interrupts = Interrupts::new();
            if press_before {
                interrupts.raise();
            }
            interrupts.during_child(|| interrupts.raise());
            if !press_before {
                interrupts.raise();
            }

            interrupts.dismiss_child_interrupts();

            assert!(interrupts.pending(), "press before: {press_before}");
        }
    }

    #[test]
    fn dismissing_forgets_earlier_children_so_a_later_press_counts() {
        let interrupts = Interrupts::new();
        interrupts.during_child(|| interrupts.raise());
        interrupts.dismiss_child_interrupts();

        interrupts.raise();
        interrupts.dismiss_child_interrupts();

        assert!(interrupts.pending());
    }
}
