//! Background probing and state reloading for the dashboard.

use crate::probing::ProbeProgress;
use anyhow::Result;
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use toly_core::AccountId;
use toly_store::RuntimeState;

/// A probe to run: it updates the state, reporting each account, and returns a summary.
pub(crate) type ProbeJob =
    Box<dyn FnOnce(&mut RuntimeState, &mut dyn FnMut(&ProbeProgress<'_>)) -> Result<String> + Send>;

/// Message from the dashboard probe worker to the event loop.
pub(super) enum ProbeMessage {
    /// One account finished; carries the state saved so far.
    Account {
        id: AccountId,
        summary: String,
        state: Box<RuntimeState>,
    },
    /// Every account finished.
    Finished(Result<String>),
}

/// A probe running on a worker thread.
pub(super) struct PendingProbe {
    receiver: Receiver<ProbeMessage>,
    /// Latest per-account progress, shown next to the spinner.
    pub(super) progress: Option<String>,
    /// Accounts already measured.
    pub(super) done: HashSet<AccountId>,
}

impl PendingProbe {
    /// Runs `probe` on its own thread, forwarding each account result as it arrives.
    pub(super) fn start(probe: ProbeJob, mut snapshot: RuntimeState) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            // Sending only fails after the dashboard has closed.
            let result = probe(&mut snapshot, &mut |progress| {
                let _ = sender.send(ProbeMessage::Account {
                    id: progress.account_id.clone(),
                    summary: format!(
                        "{}/{}, last: {}",
                        progress.completed, progress.total, progress.account_id
                    ),
                    state: Box::new(progress.state.clone()),
                });
            });
            let _ = sender.send(ProbeMessage::Finished(result));
        });
        Self {
            receiver,
            progress: None,
            done: HashSet::new(),
        }
    }

    /// For a probe nobody watches: `Some` once it has ended, with whether the job
    /// itself succeeded.
    pub(super) fn poll_end(&self) -> Option<bool> {
        loop {
            match self.receiver.try_recv() {
                Ok(ProbeMessage::Account { .. }) => {}
                Ok(ProbeMessage::Finished(result)) => return Some(result.is_ok()),
                Err(TryRecvError::Disconnected) => return Some(false),
                Err(TryRecvError::Empty) => return None,
            }
        }
    }

    /// Footer text shown while the probe runs.
    pub(super) fn status_line(&self, spinner: char) -> String {
        match &self.progress {
            Some(progress) => format!("{spinner} Probing accounts ({progress})"),
            None => format!("{spinner} Probing accounts"),
        }
    }
}

pub(super) fn sync_dashboard_state(
    pending: &mut Option<PendingProbe>,
    runtime_state: &mut RuntimeState,
    state_file: &std::path::Path,
    last_seen_mtime: &mut Option<std::time::SystemTime>,
    status: &mut String,
) {
    if let Some(probe) = pending.as_mut() {
        // Drain everything queued so one frame shows all the results received so far.
        loop {
            match probe.receiver.try_recv() {
                Ok(ProbeMessage::Account { id, summary, state }) => {
                    probe.done.insert(id);
                    *runtime_state = *state;
                    probe.progress = Some(summary);
                }
                Ok(ProbeMessage::Finished(result)) => {
                    match RuntimeState::load(state_file) {
                        Ok(updated) => {
                            *runtime_state = updated;
                            *last_seen_mtime = std::fs::metadata(state_file)
                                .and_then(|m| m.modified())
                                .ok();
                            match result {
                                Ok(summary) => *status = summary,
                                Err(err) => *status = format!("Probe error: {err:#}"),
                            }
                        }
                        Err(err) => *status = format!("State reload error: {err}"),
                    }
                    *pending = None;
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    "Probe worker stopped unexpectedly".clone_into(status);
                    *pending = None;
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    } else if let Ok(mtime) = std::fs::metadata(state_file).and_then(|m| m.modified())
        && *last_seen_mtime != Some(mtime)
    {
        if let Ok(updated) = RuntimeState::load(state_file) {
            *runtime_state = updated;
        }
        *last_seen_mtime = Some(mtime);
    }
}
