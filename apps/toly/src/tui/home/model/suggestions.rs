//! What the home suggests doing, and the alert above it.

use crate::run::agents::{AgentRoute, AgentTarget};
use crate::run::decision::Selection;
use crate::tui::QUOTA_LOW_PERCENT;
use crate::tui::home::model::MAX_SUGGESTIONS;
use crate::tui::home::model::{Action, AlertLevel, Entry, HomeData, Reading};
use crate::tui::quota::windows_left;
use chrono::TimeDelta;
use toly_core::{AccountHealth, StatusLookup};

impl HomeData<'_> {
    /// What a run entry says about the account it would use.
    fn run_detail(&self, selection: &Selection) -> String {
        let asks = self
            .statuses
            .status_for(&selection.account.id)
            .is_some_and(|status| {
                status
                    .paid_usage_offer(&selection.bucket, self.now)
                    .is_some()
            });
        if asks {
            "paid usage, asks first".to_owned()
        } else {
            self.quota_of(selection)
        }
    }

    fn quota_of(&self, selection: &Selection) -> String {
        self.statuses
            .status_for(&selection.account.id)
            .and_then(|status| windows_left(status, &selection.bucket, self.now))
            .unwrap_or_else(|| "quota unmeasured".to_owned())
    }

    pub(in crate::tui::home::model) fn run_entry(&self, route: &AgentRoute) -> Entry {
        let name = route.target.name();
        match &route.selection {
            Ok(selection) => {
                let label = if matches!(route.target, AgentTarget::Chain(_)) {
                    format!("Run {name}: {}", selection.account.id)
                } else {
                    format!("Run {name} on {}", selection.account.id)
                };
                Entry::new(
                    label,
                    self.run_detail(selection),
                    Action::Run(route.target.clone()),
                )
            }
            Err(reason) => Entry::new(
                format!("Run {name}"),
                "no account ready",
                Action::Explain(reason.clone()),
            ),
        }
    }

    pub(in crate::tui::home::model) fn probe_entry(&self, readings: &[Reading<'_>]) -> Entry {
        let detail = if self.probed.is_some() {
            "in progress".to_owned()
        } else {
            readings
                .iter()
                .filter_map(|reading| reading.status?.last_probed_at)
                .max()
                .map_or_else(
                    || "never checked".to_owned(),
                    |at| {
                        let age = self.now.signed_duration_since(at).max(TimeDelta::zero());
                        format!("checked {} ago", toly_core::format_countdown(age))
                    },
                )
        };
        Entry::new("Probe quotas", detail, Action::Probe)
    }

    /// At most [`MAX_SUGGESTIONS`] lines. The first is what `enter` does on arrival: it
    /// runs the recommended agent when an account is ready for it, and otherwise the fix.
    pub(in crate::tui::home::model) fn suggestions(
        &self,
        readings: &[Reading<'_>],
        logins: &[Entry],
    ) -> Vec<Entry> {
        if readings.is_empty() {
            return vec![
                Entry::new(
                    "Import installed CLIs",
                    "copy existing CLI logins",
                    Action::Import,
                ),
                Entry::new("Add account", "new isolated profile", Action::Add),
            ];
        }
        let recommended = self.routes.first();
        let fix = recommended.and_then(|route| {
            let AgentTarget::Provider(provider) = route.target else {
                return logins.first();
            };
            logins.iter().find(|entry| {
                matches!(&entry.action, Action::Login(id) if readings
                    .iter()
                    .any(|r| &r.account.id == id && r.account.provider == provider))
            })
        });
        let ready = self.routes.iter().find(|route| route.selection.is_ok());

        let mut lines = Vec::new();
        match (recommended, fix) {
            (Some(route), _) if route.selection.is_ok() => lines.push(self.run_entry(route)),
            (_, Some(fix)) => {
                lines.push(fix.clone());
                lines.extend(ready.map(|route| self.run_entry(route)));
            }
            _ => lines.extend(ready.map(|route| self.run_entry(route))),
        }
        if lines.is_empty() {
            lines.push(self.probe_entry(readings));
        }
        if let Some(login) = logins.first()
            && !lines.iter().any(|line| line.action == login.action)
        {
            lines.push(login.clone());
        }
        let browse_account = lines.first().and_then(|entry| self.account_of(entry));
        lines.push(Entry::new(
            "Browse sessions",
            "",
            Action::Sessions(browse_account),
        ));
        if self.routes.len() > 1 {
            lines.push(Entry::new(
                "Run another agent...",
                "",
                Action::Search("run ".to_owned()),
            ));
        }
        if !lines.iter().any(|line| line.action == Action::Probe) {
            lines.push(self.probe_entry(readings));
        }
        lines.truncate(MAX_SUGGESTIONS - 1);
        lines.push(Entry::new("Accounts", "", Action::Accounts(None)));
        lines
    }

    /// The one thing the mascot says, paired with its severity: sign-in first, then failed
    /// probe, no ready account, low quota, and a newer release.
    pub(in crate::tui::home::model) fn alert_with_level(
        &self,
        readings: &[Reading<'_>],
    ) -> Option<(AlertLevel, String)> {
        if readings.is_empty() {
            return Some((
                AlertLevel::Notice,
                "No accounts yet. Import an installed CLI or add one.".to_owned(),
            ));
        }
        let with = |health: AccountHealth| {
            readings
                .iter()
                .filter(move |reading| reading.health == health)
                .map(|reading| &reading.account.id)
        };
        if let Some(id) = with(AccountHealth::AuthRequired).next() {
            let others = with(AccountHealth::AuthRequired).count() - 1;
            let text = if others == 0 {
                format!("{id} logged out. One sign-in fixes it.")
            } else {
                format!("{id} and {others} more logged out.")
            };
            return Some((AlertLevel::Warn, text));
        }
        if let Some(id) = with(AccountHealth::ProbeError).next() {
            return Some((
                AlertLevel::Danger,
                format!("{id}: the last probe failed."),
            ));
        }
        if !self.routes.is_empty() && self.routes.iter().all(|route| route.selection.is_err()) {
            return Some((
                AlertLevel::Danger,
                "No account is ready right now.".to_owned(),
            ));
        }
        let low = self
            .routes
            .first()
            .and_then(|route| route.selection.as_ref().ok())
            .and_then(|selection| {
                let status = self.statuses.status_for(&selection.account.id)?;
                let left = status.lowest_remaining_percent(&selection.bucket, self.now)?;
                (left.value() < QUOTA_LOW_PERCENT).then(|| {
                    (
                        AlertLevel::Warn,
                        format!("{} is running out: {left} left.", selection.account.id),
                    )
                })
            });
        low.or_else(|| {
            self.update.map(|version| {
                (
                    AlertLevel::Notice,
                    format!("toly {version} is out. Run /update or toly update"),
                )
            })
        })
    }
}
