//! The state the interface shows, kept up to date.

use crate::tui::probe::{PendingProbe, sync_dashboard_state};
use crate::tui::refresh::Schedule;
use crate::tui::run::host::Host;
use chrono::{DateTime, Utc};
use std::path::Path;
use std::time::SystemTime;
use toly_core::StatusLookup;
use toly_core::{AccountId, AccountStatus};
use toly_store::{RefreshSettings, RuntimeState};

/// What keeps the shown state current: the state file, the probe the user watches and
/// the automatic refreshes behind it.
pub(in crate::tui::run) struct Feed<'a> {
    pub(in crate::tui::run) pending: Option<PendingProbe>,
    pub(in crate::tui::run) schedule: Schedule,
    pub(in crate::tui::run) refreshing: Vec<(AccountId, PendingProbe)>,
    state_file: &'a Path,
    seen: Option<SystemTime>,
}

impl<'a> Feed<'a> {
    pub(in crate::tui::run) fn new(state_file: &'a Path, refresh: RefreshSettings) -> Self {
        Self {
            pending: None,
            schedule: Schedule::new(refresh),
            refreshing: Vec::new(),
            state_file,
            seen: modified(state_file),
        }
    }

    /// Takes in what the probes reported, or what another process saved.
    pub(in crate::tui::run) fn sync(&mut self, state: &mut RuntimeState, status: &mut String) {
        sync_dashboard_state(
            &mut self.pending,
            state,
            self.state_file,
            &mut self.seen,
            status,
        );
        self.end_refreshes(state);
    }

    fn end_refreshes(&mut self, state: &mut RuntimeState) {
        let mut ended = Vec::new();
        self.refreshing.retain(|(account, probe)| {
            let end = probe.poll_end();
            ended.extend(end.map(|ok| (account.clone(), ok)));
            end.is_none()
        });
        if ended.is_empty() {
            return;
        }
        self.reload(state);
        for (account, ok) in ended {
            // A provider that failed is recorded in the state, not in the job's result.
            let failed = !ok
                || state
                    .statuses
                    .status_for(&account)
                    .is_some_and(|status: &AccountStatus| status.last_probe_error.is_some());
            self.schedule.finished(&account, failed);
        }
    }

    /// Starts the refreshes that are due. They wait while the user watches a probe.
    pub(in crate::tui::run) fn refresh(
        &mut self,
        host: &impl Host,
        state: &RuntimeState,
        now: DateTime<Utc>,
    ) {
        if self.pending.is_some() {
            return;
        }
        for account in self
            .schedule
            .take_due(host.accounts(), &state.statuses, now)
        {
            let job = host.probe_job(Some(&account));
            let probe = PendingProbe::start(job, state.clone());
            self.refreshing.push((account, probe));
        }
    }

    /// Reads the state that a command which had the terminal may have changed.
    pub(in crate::tui::run) fn reload(&mut self, state: &mut RuntimeState) {
        // On failure the shown state is kept; the next change of the file is read again.
        if let Ok(saved) = RuntimeState::load(self.state_file) {
            *state = saved;
            self.seen = modified(self.state_file);
        }
    }

    /// Starts the watched probe of one account, or of all of them, unless one is
    /// already running; whether it started.
    pub(in crate::tui::run) fn probe(
        &mut self,
        host: &impl Host,
        only: Option<&AccountId>,
        state: &RuntimeState,
    ) -> bool {
        let idle = self.pending.is_none();
        if idle {
            let now = Utc::now();
            let asked = host.accounts().iter().map(|account| &account.id);
            for account in asked.filter(|id| only.is_none_or(|only| only == *id)) {
                self.schedule.attempted(account, now);
            }
            self.pending = Some(PendingProbe::start(host.probe_job(only), state.clone()));
        }
        idle
    }
}

fn modified(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}
