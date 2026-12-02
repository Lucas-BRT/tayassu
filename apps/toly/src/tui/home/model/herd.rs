//! The accounts as armadillos: how each one stands and what can be done with it.

use crate::tui::home::model::JUST_CONNECTED;
use crate::tui::home::model::login_entry;
use crate::tui::home::model::{Action, Entry, HomeData, Member, Reading};
use crate::tui::quota::windows_left;
use toly_core::{
    AccountConfig, AccountHealth, AccountId, AccountStatus, ModelBucket, StatusLookup,
};
use toly_mascot::{Coat, Posture};

impl<'a> HomeData<'a> {
    pub(in crate::tui::home::model) fn readings(&self) -> Vec<Reading<'a>> {
        let bucket = ModelBucket::default_bucket();
        let mut accounts: Vec<&AccountConfig> = self.accounts.iter().collect();
        // Accounts from before connection times were recorded come first, in file order.
        accounts.sort_by_key(|account| account.connected_at);
        accounts
            .into_iter()
            .map(|account| {
                let status = self.statuses.status_for(&account.id);
                Reading {
                    account,
                    status,
                    health: AccountStatus::classify(account, status, &bucket, self.now),
                }
            })
            .collect()
    }

    pub(in crate::tui::home::model) fn herd(&self, readings: &[Reading<'_>]) -> Vec<Member> {
        let enabled: Vec<_> = readings
            .iter()
            .filter(|reading| reading.account.enabled)
            .collect();
        let providers: Vec<_> = enabled.iter().map(|r| r.account.provider).collect();
        enabled
            .into_iter()
            .zip(Coat::for_connected(&providers))
            .enumerate()
            .map(|(position, (reading, by_position))| {
                let account = reading.account;
                // A recorded shade keeps its armadillo when other accounts come and go.
                let coat = match account.shade {
                    Some(shade) if position > 0 => {
                        Coat::companion(account.provider, usize::from(shade.index()))
                    }
                    _ => by_position,
                };
                let (posture, state) = self.posture(reading);
                Member {
                    id: account.id.clone(),
                    provider: account.provider,
                    coat,
                    posture,
                    state,
                    detail: self.detail(reading, state),
                    actions: self.account_actions(reading, readings),
                }
            })
            .collect()
    }

    fn detail(&self, reading: &Reading<'_>, state: &str) -> String {
        let account = reading.account;
        let mut parts = vec![
            account.id.to_string(),
            account.provider.to_string(),
            state.to_owned(),
        ];
        match reading.health {
            // The next step is in the list, and old quota would mislead.
            AccountHealth::AuthRequired | AccountHealth::ProbeError => {}
            AccountHealth::Cooling(left) => parts
                .extend(left.map(|left| format!("back in {}", toly_core::format_countdown(left)))),
            _ => parts.push(
                reading
                    .status
                    .and_then(|status| {
                        windows_left(status, &ModelBucket::default_bucket(), self.now)
                    })
                    .unwrap_or_else(|| "quota unmeasured".to_owned()),
            ),
        }
        parts.join(" | ")
    }

    fn account_actions(&self, reading: &Reading<'_>, readings: &[Reading<'_>]) -> Vec<Entry> {
        let id = reading.account.id.clone();
        let first = if reading.health == AccountHealth::AuthRequired {
            login_entry(id.clone())
        } else {
            Entry::new(
                format!("Run {} on {id}", reading.account.provider),
                "this account only, no failover",
                Action::RunOn(id.clone()),
            )
        };
        vec![
            first,
            Entry::new(
                "Continue last session",
                "this account in current folder",
                Action::ResumeLast(id.clone()),
            ),
            Entry::new("Browse sessions", "", Action::Sessions(Some(id.clone()))),
            Entry::new("Account details", "", Action::Accounts(Some(id.clone()))),
            Entry::new("Run options", "", Action::Options(id)),
            self.probe_entry(readings),
            Entry::new("Accounts", "", Action::Accounts(None)),
        ]
    }

    /// The account `entry` runs or logs in.
    pub(in crate::tui::home::model) fn account_of(&self, entry: &Entry) -> Option<AccountId> {
        match &entry.action {
            Action::Login(id) => Some(id.clone()),
            Action::Run(target) => {
                let route = self.routes.iter().find(|route| &route.target == target)?;
                let selection = route.selection.as_ref().ok()?;
                Some(selection.account.id.clone())
            }
            _ => None,
        }
    }

    fn posture(&self, reading: &Reading<'_>) -> (Posture, &'static str) {
        if self
            .probed
            .is_some_and(|done| !done.contains(&reading.account.id))
        {
            return (Posture::Trot, Posture::Trot.label());
        }
        match reading.health {
            AccountHealth::AuthRequired => (Posture::Peeking, Posture::Peeking.label()),
            AccountHealth::Cooling(_) => (Posture::Ball, Posture::Ball.label()),
            AccountHealth::Exhausted => (Posture::Ball, "no quota"),
            AccountHealth::ProbeError => (Posture::Open, "probe error"),
            AccountHealth::Unknown => (Posture::Open, "unmeasured"),
            AccountHealth::Disabled | AccountHealth::Partial | AccountHealth::Ready => {
                let just_connected = reading
                    .account
                    .connected_at
                    .is_some_and(|at| self.now.signed_duration_since(at) < JUST_CONNECTED);
                if just_connected {
                    (Posture::Rolling, Posture::Rolling.label())
                } else {
                    (Posture::Open, Posture::Open.label())
                }
            }
        }
    }
}
