//! The accounts as armadillos: how each one stands and what can be done with it.

use crate::run::agents::AgentRoute;
use crate::tui::QUOTA_LOW_PERCENT;
use crate::tui::home::model::JUST_CONNECTED;
use crate::tui::home::model::login_entry;
use crate::tui::home::model::{Action, AlertLevel, Entry, HomeData, Member, Reading};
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
                let recommended_route = self.routes.first().filter(|route| {
                    route
                        .selection
                        .as_ref()
                        .is_ok_and(|selection| selection.account.id == account.id)
                });
                let (balloon_level, balloon) = self.balloon(reading, recommended_route.is_some());
                let (detail, detail_extra) = self.detail(reading, state);
                Member {
                    id: account.id.clone(),
                    provider: account.provider,
                    coat,
                    posture,
                    state,
                    balloon_level,
                    balloon,
                    detail,
                    detail_extra,
                    actions: self.account_actions(reading, readings, recommended_route),
                }
            })
            .collect()
    }

    fn detail(&self, reading: &Reading<'_>, state: &str) -> (String, Option<String>) {
        let account = reading.account;
        let extra = match reading.health {
            // The next step is in the list, and old quota would mislead.
            AccountHealth::AuthRequired | AccountHealth::ProbeError => None,
            AccountHealth::Cooling(left) => {
                left.map(|left| format!("back in {}", toly_core::format_countdown(left)))
            }
            _ => Some(
                self.account_windows_left(reading)
                    .unwrap_or_else(|| "quota unmeasured".to_owned()),
            ),
        };
        let mut parts = vec![
            account.id.to_string(),
            account.provider.to_string(),
            state.to_owned(),
        ];
        if let Some(extra) = &extra {
            parts.push(extra.clone());
        }
        (parts.join(" | "), extra)
    }

    fn route_bucket(&self, reading: &Reading<'a>) -> Option<&'a ModelBucket> {
        self.routes
            .iter()
            .filter_map(|route| route.selection.as_ref().ok())
            .find(|selection| selection.account.id == reading.account.id)
            .map(|selection| &selection.bucket)
    }

    fn first_active_window_bucket(&self, status: &'a AccountStatus) -> Option<&'a ModelBucket> {
        status
            .windows
            .iter()
            .find(|w| w.remaining.is_some() && w.resets_at.is_none_or(|r| r > self.now))
            .map(|w| &w.bucket)
    }

    fn account_bucket(&self, reading: &Reading<'a>) -> Option<&'a ModelBucket> {
        self.route_bucket(reading).or_else(|| {
            reading
                .status
                .and_then(|s| self.first_active_window_bucket(s))
        })
    }

    fn account_windows_left(&self, reading: &Reading<'a>) -> Option<String> {
        let status = reading.status?;
        let default = ModelBucket::default_bucket();
        self.route_bucket(reading)
            .and_then(|bucket| windows_left(status, bucket, self.now))
            .or_else(|| windows_left(status, &default, self.now))
            .or_else(|| {
                self.first_active_window_bucket(status)
                    .and_then(|bucket| windows_left(status, bucket, self.now))
            })
    }

    fn balloon(&self, reading: &Reading<'_>, is_recommended: bool) -> (AlertLevel, Option<String>) {
        match reading.health {
            AccountHealth::AuthRequired => (
                AlertLevel::Warn,
                Some("Sign-in needed. Enter runs provider login.".to_owned()),
            ),
            AccountHealth::ProbeError => {
                (AlertLevel::Danger, Some("Last probe failed.".to_owned()))
            }
            AccountHealth::Cooling(left) => (
                AlertLevel::Warn,
                Some(left.map_or_else(
                    || "Cooling down right now.".to_owned(),
                    |duration| {
                        format!(
                            "Resting — back in {}.",
                            toly_core::format_countdown(duration)
                        )
                    },
                )),
            ),
            AccountHealth::Exhausted => {
                (AlertLevel::Danger, Some("Out of quota for now.".to_owned()))
            }
            AccountHealth::Disabled => (AlertLevel::Info, None),
            AccountHealth::Unknown | AccountHealth::Partial | AccountHealth::Ready => {
                let low = reading.status.and_then(|status| {
                    let bucket = self
                        .account_bucket(reading)
                        .cloned()
                        .unwrap_or_else(ModelBucket::default_bucket);
                    let left = status.lowest_remaining_percent(&bucket, self.now)?;
                    (left.value() < QUOTA_LOW_PERCENT).then(|| format!("Running low: {left} left."))
                });
                if low.is_some() {
                    return (AlertLevel::Warn, low);
                }
                let just_connected = reading
                    .account
                    .connected_at
                    .is_some_and(|at| self.now.signed_duration_since(at) < JUST_CONNECTED);
                if just_connected {
                    return (AlertLevel::Info, Some("Just rolled in — ready!".to_owned()));
                }
                if is_recommended {
                    return match self.update {
                        Some(version) => (
                            AlertLevel::Notice,
                            Some(format!("toly {version} is out. Run /update or toly update")),
                        ),
                        None => (AlertLevel::Info, Some("Ready to roll.".to_owned())),
                    };
                }
                (AlertLevel::Info, None)
            }
        }
    }

    fn account_actions(
        &self,
        reading: &Reading<'_>,
        readings: &[Reading<'_>],
        recommended_route: Option<&AgentRoute>,
    ) -> Vec<Entry> {
        let id = reading.account.id.clone();
        let first = if let Some(route) = recommended_route {
            self.run_entry(route)
        } else if reading.health == AccountHealth::AuthRequired {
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
            Entry::new(
                "Account details",
                "quotas, login, profile",
                Action::Accounts(Some(id.clone())),
            ),
            Entry::new("Add account", "new isolated profile", Action::Add),
            Entry::new(
                "Import installed CLIs",
                "copy existing CLI logins",
                Action::Import,
            ),
            Entry::new(
                "Browse sessions",
                "saved or active sessions",
                Action::Sessions(Some(id.clone())),
            ),
            Entry::new("Run options", "model, policy, dry run", Action::Options(id)),
            self.probe_entry(readings),
            Entry::new("All accounts", "list, sort, filter", Action::Accounts(None)),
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
