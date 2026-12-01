//! The processes using an account.

use crate::quota::status::AccountStatus;

impl AccountStatus {
    /// Registers a live session owned by process `pid`.
    pub fn add_session(&mut self, pid: u32) {
        self.add_session_with_token(pid, None);
    }

    /// Registers a live session owned by process `pid` with an optional start-time `token`.
    pub fn add_session_with_token(&mut self, pid: u32, token: Option<u64>) {
        if !self.session_pids.contains(&pid) {
            self.session_pids.push(pid);
        }
        if let Some(token) = token {
            self.session_tokens.insert(pid, token);
        }
        self.sync_session_count();
    }

    /// Unregisters the session owned by process `pid`.
    pub fn remove_session(&mut self, pid: u32) {
        self.session_pids.retain(|&owner| owner != pid);
        self.session_tokens.remove(&pid);
        self.sync_session_count();
    }

    /// Returns `true` when the stored count disagrees with the sessions still alive.
    #[must_use]
    pub fn sessions_stale(&self, is_alive: impl Fn(u32) -> bool) -> bool {
        let live = self
            .session_pids
            .iter()
            .filter(|&&pid| is_alive(pid))
            .count();
        u32::try_from(live) != Ok(self.active_sessions)
    }

    /// Drops sessions whose owning process is gone and resyncs the counter.
    pub fn prune_sessions(&mut self, is_alive: impl Fn(u32) -> bool) {
        self.session_pids.retain(|&pid| is_alive(pid));
        self.session_tokens
            .retain(|pid, _| self.session_pids.contains(pid));
        self.sync_session_count();
    }

    /// Checks whether any recorded session is dead or had its PID recycled.
    #[must_use]
    pub fn sessions_stale_with(&self, process_token: impl Fn(u32) -> Option<u64>) -> bool {
        let live = self
            .session_pids
            .iter()
            .filter(|&&pid| self.pid_matches_token(pid, &process_token))
            .count();
        u32::try_from(live) != Ok(self.active_sessions)
    }

    /// Drops sessions whose owning process exited or whose PID was recycled.
    pub fn prune_sessions_with(&mut self, process_token: impl Fn(u32) -> Option<u64>) {
        let tokens = &self.session_tokens;
        self.session_pids.retain(|&pid| match process_token(pid) {
            None => false,
            Some(actual) => tokens.get(&pid).is_none_or(|&expected| actual == expected),
        });
        self.session_tokens
            .retain(|pid, _| self.session_pids.contains(pid));
        self.sync_session_count();
    }

    fn pid_matches_token(&self, pid: u32, process_token: &impl Fn(u32) -> Option<u64>) -> bool {
        match process_token(pid) {
            None => false,
            Some(actual) => self
                .session_tokens
                .get(&pid)
                .is_none_or(|&expected| actual == expected),
        }
    }

    fn sync_session_count(&mut self) {
        self.active_sessions = u32::try_from(self.session_pids.len()).unwrap_or(u32::MAX);
    }
}
