//! The processes using an account.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The `toly run` processes using one account.
///
/// Each process appears once and only a listed process has a start time. How many there
/// are is always what is listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredSessions", into = "StoredSessions")]
pub struct Sessions {
    pids: Vec<u32>,
    /// OS process start-time ticks by PID, to detect that a PID was reused.
    start_ticks: BTreeMap<u32, u64>,
}

/// [`Sessions`] as `state.json` has them.
#[derive(Serialize, Deserialize)]
struct StoredSessions {
    /// Written for other readers of the file; what is listed is what counts.
    #[serde(default)]
    active_sessions: u32,
    #[serde(default)]
    session_pids: Vec<u32>,
    #[serde(
        rename = "session_start_ticks",
        alias = "session_tokens",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    // The PIDs stay text here: read as a flattened part of a record, a map key is not
    // turned back into a number.
    start_ticks: BTreeMap<String, u64>,
}

impl From<StoredSessions> for Sessions {
    /// The state is written by toly itself, so what disagrees is mended rather than
    /// refused.
    fn from(stored: StoredSessions) -> Self {
        let mut sessions = Self::default();
        for pid in stored.session_pids {
            sessions.add(pid, stored.start_ticks.get(&pid.to_string()).copied());
        }
        sessions
    }
}

impl From<Sessions> for StoredSessions {
    fn from(sessions: Sessions) -> Self {
        Self {
            active_sessions: sessions.count(),
            session_pids: sessions.pids,
            start_ticks: sessions
                .start_ticks
                .into_iter()
                .map(|(pid, ticks)| (pid.to_string(), ticks))
                .collect(),
        }
    }
}

impl Sessions {
    /// How many processes are using the account.
    #[must_use]
    pub fn count(&self) -> u32 {
        u32::try_from(self.pids.len()).unwrap_or(u32::MAX)
    }

    /// The processes, in the order they started using the account.
    #[must_use]
    pub fn pids(&self) -> &[u32] {
        &self.pids
    }

    /// Registers the session of process `pid`, with its start time if known.
    pub fn add(&mut self, pid: u32, start_ticks: Option<u64>) {
        if !self.pids.contains(&pid) {
            self.pids.push(pid);
        }
        if let Some(ticks) = start_ticks {
            self.start_ticks.insert(pid, ticks);
        }
    }

    /// Unregisters the session of process `pid`.
    pub fn remove(&mut self, pid: u32) {
        self.retain(|owner| owner != pid);
    }

    /// Whether a listed process is not alive.
    #[must_use]
    pub fn any_dead(&self, is_alive: impl Fn(u32) -> bool) -> bool {
        self.pids.iter().any(|&pid| !is_alive(pid))
    }

    /// Drops the sessions whose process is gone.
    pub fn prune_dead(&mut self, is_alive: impl Fn(u32) -> bool) {
        self.retain(is_alive);
    }

    /// Whether a listed process exited or its PID now belongs to another one.
    /// `start_ticks_of` is the start time of a live process.
    #[must_use]
    pub fn any_gone(&self, start_ticks_of: impl Fn(u32) -> Option<u64>) -> bool {
        self.pids
            .iter()
            .any(|&pid| !self.is_still(pid, start_ticks_of(pid)))
    }

    /// Drops the sessions whose process exited or whose PID was reused.
    pub fn prune_gone(&mut self, start_ticks_of: impl Fn(u32) -> Option<u64>) {
        let gone: Vec<u32> = self
            .pids
            .iter()
            .copied()
            .filter(|&pid| !self.is_still(pid, start_ticks_of(pid)))
            .collect();
        self.retain(|pid| !gone.contains(&pid));
    }

    /// Whether the live process that has `pid` and started at `actual` is the recorded one.
    fn is_still(&self, pid: u32, actual: Option<u64>) -> bool {
        actual.is_some_and(|actual| {
            self.start_ticks
                .get(&pid)
                .is_none_or(|&recorded| recorded == actual)
        })
    }

    fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.pids.retain(|&pid| keep(pid));
        self.start_ticks.retain(|pid, _| self.pids.contains(pid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AccountStatus;

    #[test]
    fn a_session_with_a_start_time_survives_inside_the_record_of_an_account() {
        let mut status = AccountStatus::empty("work".parse().expect("id"));
        status.sessions.add(10, Some(100));
        status.sessions.add(9, None);

        let saved = serde_json::to_string(&status).expect("json");
        let loaded: AccountStatus = serde_json::from_str(&saved).expect("saved record");

        assert_eq!(loaded, status);
        for stored in [
            r#""active_sessions":2"#,
            r#""session_pids":[10,9]"#,
            r#""session_start_ticks":{"10":100}"#,
        ] {
            assert!(saved.contains(stored), "{saved}");
        }
    }

    #[test]
    fn a_stored_count_or_stray_entry_that_disagrees_is_mended() {
        let stored = r#"{"active_sessions":7,"session_pids":[3,3,5],
            "session_start_ticks":{"5":50,"9":90}}"#;

        let sessions: Sessions = serde_json::from_str(stored).expect("sessions");

        assert_eq!(sessions.pids(), [3, 5]);
        assert_eq!(sessions.count(), 2);
        assert_eq!(
            serde_json::to_string(&sessions).expect("json"),
            r#"{"active_sessions":2,"session_pids":[3,5],"session_start_ticks":{"5":50}}"#
        );
    }

    #[test]
    fn dead_session_pids_are_pruned() {
        const LIVE_PID: u32 = 10;
        const DEAD_PID: u32 = 20;
        let mut status = AccountStatus::empty("a".parse().expect("id"));
        status.sessions.add(LIVE_PID, None);
        status.sessions.add(DEAD_PID, None);
        assert_eq!(status.sessions.count(), 2);

        let alive = |pid: u32| pid == LIVE_PID;
        assert!(status.sessions.any_dead(alive));
        status.sessions.prune_dead(alive);
        assert_eq!(status.sessions.count(), 1);
        assert!(!status.sessions.any_dead(alive));

        status.sessions.remove(LIVE_PID);
        assert_eq!(status.sessions.count(), 0);
    }

    #[test]
    fn recycled_pid_session_is_detected_and_pruned() {
        const REUSED_PID: u32 = 42;
        const OLD_START_TOKEN: u64 = 1000;
        const NEW_START_TOKEN: u64 = 2000;

        let mut status = AccountStatus::empty("a".parse().expect("id"));
        status.sessions.add(REUSED_PID, Some(OLD_START_TOKEN));
        assert_eq!(status.sessions.count(), 1);

        let token_lookup = |pid: u32| (pid == REUSED_PID).then_some(NEW_START_TOKEN);
        assert!(status.sessions.any_gone(token_lookup));
        status.sessions.prune_gone(token_lookup);
        assert_eq!(status.sessions.count(), 0);
        assert!(
            !serde_json::to_string(&status)
                .expect("json")
                .contains("session_start_ticks")
        );
    }
}
