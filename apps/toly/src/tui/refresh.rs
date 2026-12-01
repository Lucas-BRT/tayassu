//! When the dashboard reads each account again by itself.

use chrono::{DateTime, TimeDelta, Utc};
use std::collections::HashMap;
use toly_core::{AccountConfig, AccountId, AccountStatus, StatusLookup};
use toly_store::RefreshSettings;

/// Longest wait after repeated failures, unless the interval itself is longer.
const LONGEST_BACKOFF: TimeDelta = TimeDelta::minutes(30);

/// What the dashboard did about one account since it opened.
#[derive(Debug, Clone, Copy, Default)]
struct History {
    attempted: Option<DateTime<Utc>>,
    /// Failures in a row.
    failures: u32,
    running: bool,
}

/// Decides which accounts are due, one at a time each.
#[derive(Debug, Default)]
pub(super) struct Schedule {
    settings: RefreshSettings,
    history: HashMap<AccountId, History>,
}

impl Schedule {
    pub(super) fn new(settings: RefreshSettings) -> Self {
        Self {
            settings,
            history: HashMap::new(),
        }
    }

    /// Follows other settings from now on, keeping what was done about each account.
    pub(super) fn follow(&mut self, settings: RefreshSettings) {
        self.settings = settings;
    }

    /// The enabled accounts to read at `now`, which are then running.
    ///
    /// An account is due when both its last reading and the last attempt on it are older
    /// than the wait, so that opening the dashboard does not repeat a recent reading.
    pub(super) fn take_due(
        &mut self,
        accounts: &[AccountConfig],
        statuses: &[AccountStatus],
        now: DateTime<Utc>,
    ) -> Vec<AccountId> {
        let mut due = Vec::new();
        for account in accounts.iter().filter(|account| account.enabled) {
            let Some(interval) = self.settings.interval(account.provider) else {
                continue;
            };
            let history = self.history.entry(account.id.clone()).or_default();
            if history.running {
                continue;
            }
            let read = statuses
                .status_for(&account.id)
                .and_then(|status| status.last_probed_at);
            // A time ahead of the clock, which was then set back, counts as now.
            let latest = read.max(history.attempted).map(|time| time.min(now));
            let wait = wait_after(interval, history.failures);
            if latest.is_none_or(|time| now - time >= wait) {
                history.running = true;
                history.attempted = Some(now);
                due.push(account.id.clone());
            }
        }
        due
    }

    /// Records an attempt made outside the schedule, such as a probe the user asked for.
    pub(super) fn attempted(&mut self, account: &AccountId, now: DateTime<Utc>) {
        self.history.entry(account.clone()).or_default().attempted = Some(now);
    }

    /// Ends a read that [`Self::take_due`] started.
    pub(super) fn finished(&mut self, account: &AccountId, failed: bool) {
        let history = self.history.entry(account.clone()).or_default();
        history.running = false;
        history.failures = if failed {
            history.failures.saturating_add(1)
        } else {
            0
        };
    }
}

/// The interval, doubled for every failure in a row.
fn wait_after(interval: std::time::Duration, failures: u32) -> TimeDelta {
    let interval = TimeDelta::from_std(interval).unwrap_or(TimeDelta::MAX);
    let longest = interval.max(LONGEST_BACKOFF);
    1_i32
        .checked_shl(failures)
        .filter(|factor| *factor > 0)
        .and_then(|factor| interval.checked_mul(factor))
        .map_or(longest, |wait| wait.min(longest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_core::ProviderKind;
    use toly_store::RefreshInterval;

    fn account(id: &str, provider: ProviderKind) -> AccountConfig {
        AccountConfig::new(
            id.parse().expect("id"),
            provider,
            id.parse().expect("label"),
        )
    }

    fn read_at(account: &AccountConfig, at: DateTime<Utc>) -> AccountStatus {
        let mut status = AccountStatus::empty(account.id.clone());
        status.last_probed_at = Some(at);
        status
    }

    fn names(due: &[AccountId]) -> Vec<&str> {
        due.iter().map(AccountId::as_str).collect()
    }

    fn start() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).expect("time")
    }

    /// Round intervals, so that the tests do not depend on the defaults.
    fn settings() -> RefreshSettings {
        RefreshSettings {
            claude: RefreshInterval::from_mins(10),
            codex: RefreshInterval::from_mins(1),
            ..RefreshSettings::default()
        }
    }

    fn after(seconds: i64) -> DateTime<Utc> {
        start() + TimeDelta::seconds(seconds)
    }

    #[test]
    fn each_provider_waits_its_own_interval_from_the_last_reading() {
        let accounts = [
            account("work", ProviderKind::Claude),
            account("side", ProviderKind::Codex),
        ];
        let statuses: Vec<_> = accounts.iter().map(|a| read_at(a, start())).collect();
        let mut schedule = Schedule::new(settings());

        assert_eq!(schedule.take_due(&accounts, &statuses, after(59)).len(), 0);
        let due = schedule.take_due(&accounts, &statuses, after(60));
        assert_eq!(names(&due), ["side"]);
        // Still running, so only the other one becomes due.
        let due = schedule.take_due(&accounts, &statuses, after(600));
        assert_eq!(names(&due), ["work"]);
    }

    #[test]
    fn unread_accounts_are_due_at_once_and_disabled_or_custom_ones_never() {
        let mut off = account("off", ProviderKind::Codex);
        off.enabled = false;
        let accounts = [
            account("new", ProviderKind::Claude),
            off,
            account("own", ProviderKind::Custom),
        ];
        let mut schedule = Schedule::new(settings());

        let due = schedule.take_due(&accounts, &[], start());

        assert_eq!(names(&due), ["new"]);
    }

    #[test]
    fn failures_double_the_wait_up_to_a_limit_and_a_success_restores_it() {
        let accounts = [account("side", ProviderKind::Codex)];
        let mut schedule = Schedule::new(settings());
        let id = accounts[0].id.clone();
        let mut now = 0;
        assert_eq!(schedule.take_due(&accounts, &[], after(now)).len(), 1);

        for wait in [120, 240, 480, 960, 1800, 1800] {
            schedule.finished(&id, true);
            let early = schedule.take_due(&accounts, &[], after(now + wait - 1));
            assert_eq!(early.len(), 0, "before {wait} s");
            now += wait;
            assert_eq!(schedule.take_due(&accounts, &[], after(now)).len(), 1);
        }
        schedule.finished(&id, false);

        assert_eq!(schedule.take_due(&accounts, &[], after(now + 60)).len(), 1);
    }

    #[test]
    fn an_attempt_made_elsewhere_or_a_clock_set_back_delays_by_one_interval() {
        let accounts = [account("side", ProviderKind::Codex)];
        let mut schedule = Schedule::new(settings());
        schedule.attempted(&accounts[0].id, start());
        assert_eq!(schedule.take_due(&accounts, &[], after(59)).len(), 0);

        let ahead = [read_at(&accounts[0], after(86_400))];
        let mut schedule = Schedule::new(settings());

        assert_eq!(schedule.take_due(&accounts, &ahead, start()).len(), 0);
        assert_eq!(schedule.take_due(&accounts, &[], after(60)).len(), 1);
    }

    #[test]
    fn nothing_is_due_when_automatic_refresh_is_off() {
        let settings = RefreshSettings {
            enabled: false,
            ..RefreshSettings::default()
        };
        let accounts = [account("side", ProviderKind::Codex)];

        let due = Schedule::new(settings).take_due(&accounts, &[], start());

        assert_eq!(due.len(), 0);
    }

    #[test]
    fn a_very_long_run_of_failures_stays_at_the_limit() {
        let interval = std::time::Duration::from_secs(30);

        assert_eq!(wait_after(interval, u32::MAX), LONGEST_BACKOFF);
        let hour = std::time::Duration::from_secs(3600);
        assert_eq!(wait_after(hour, 5), TimeDelta::hours(1));
    }
}
