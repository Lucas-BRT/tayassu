//! What the home says about the accounts: armadillos, alert, suggestions and search.

mod entry;
use entry::login_entry;
pub(in crate::tui::home) use entry::{Action, Entry};
mod herd;
mod search;
mod suggestions;

use crate::run::agents::AgentRoute;
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::HashSet;
use toly_core::{AccountConfig, AccountHealth, AccountId, AccountStatus, ProviderKind};
use toly_mascot::{Coat, Posture};

/// Most suggestions listed under the prompt.
pub(in crate::tui::home) const MAX_SUGGESTIONS: usize = 5;

/// For how long after being connected an account rolls in.
const JUST_CONNECTED: TimeDelta = TimeDelta::minutes(10);

/// Prefix that opens the command palette.
pub(in crate::tui::home) const PALETTE_PREFIX: char = '/';

/// The armadillo of one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::home) struct Member {
    pub(in crate::tui::home) id: AccountId,
    pub(in crate::tui::home) provider: ProviderKind,
    pub(in crate::tui::home) coat: Coat,
    pub(in crate::tui::home) posture: Posture,
    /// The state in words, so that it does not depend on the drawing or on colour.
    pub(in crate::tui::home) state: &'static str,
    /// What this armadillo says in the speech balloon while selected.
    pub(in crate::tui::home) balloon: Option<String>,
    /// Everything shown about the account while it is selected.
    pub(in crate::tui::home) detail: String,
    /// The lines listed while it is selected.
    pub(in crate::tui::home) actions: Vec<Entry>,
}

impl Member {
    /// The state, when the account needs attention.
    pub(in crate::tui::home) fn alert(&self) -> Option<&'static str> {
        let fine = [Posture::Open.label(), Posture::Rolling.label()];
        Some(self.state).filter(|state| !fine.contains(state))
    }
}

/// What the home is built from.
#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct HomeData<'a> {
    pub(in crate::tui) accounts: &'a [AccountConfig],
    pub(in crate::tui) statuses: &'a [AccountStatus],
    pub(in crate::tui) routes: &'a [AgentRoute],
    /// While a probe runs, the accounts it has already measured.
    pub(in crate::tui) probed: Option<&'a HashSet<AccountId>>,
    /// A newer release known from the last update check.
    pub(in crate::tui) update: Option<&'a str>,
    pub(in crate::tui) now: DateTime<Utc>,
}

/// The content of the home at one instant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct HomeModel {
    /// Counts shown in the title.
    pub(in crate::tui::home) summary: String,
    /// What the mascot says, one thing at a time.
    pub(in crate::tui::home) alert: Option<String>,
    /// Enabled accounts from the first connected, which is the main armadillo.
    pub(in crate::tui::home) herd: Vec<Member>,
    /// The armadillo of the account the first suggestion is about, else the main one.
    pub(in crate::tui::home) recommended: usize,
    pub(in crate::tui::home) suggestions: Vec<Entry>,
    accounts: Vec<Entry>,
    actions: Vec<Entry>,
    commands: Vec<Entry>,
}

/// An account with what is known about it now.
struct Reading<'a> {
    account: &'a AccountConfig,
    status: Option<&'a AccountStatus>,
    health: AccountHealth,
}

impl HomeModel {
    pub(in crate::tui) fn new(data: HomeData<'_>) -> Self {
        let readings = data.readings();
        let herd = data.herd(&readings);
        let logins: Vec<Entry> = readings
            .iter()
            .filter(|reading| reading.health == AccountHealth::AuthRequired)
            .map(|reading| login_entry(reading.account.id.clone()))
            .collect();
        let summary = if readings.is_empty() {
            "no accounts".to_owned()
        } else {
            let ready = readings
                .iter()
                .filter(|r| matches!(r.health, AccountHealth::Ready | AccountHealth::Partial))
                .count();
            let mut summary = format!("{ready} ready");
            if !logins.is_empty() {
                let verb = if logins.len() == 1 { "needs" } else { "need" };
                summary = format!("{summary}, {} {verb} login", logins.len());
            }
            summary
        };
        let accounts = readings
            .iter()
            .map(|reading| Entry {
                section: "ACCOUNTS",
                label: reading.account.id.to_string(),
                detail: format!(
                    "{}, {}",
                    reading.account.provider,
                    reading.health.dashboard_badge()
                ),
                action: Action::Accounts(Some(reading.account.id.clone())),
            })
            .collect();
        let mut actions: Vec<Entry> = data
            .routes
            .iter()
            .map(|route| data.run_entry(route))
            .collect();
        actions.extend(logins.iter().cloned());
        actions.push(data.probe_entry(&readings));
        actions.push(Entry::new("Open accounts", "", Action::Accounts(None)));
        actions.push(Entry::new(
            "Telemetry",
            "cache hits, tokens, latency",
            Action::Telemetry(None),
        ));
        let suggestions = data.suggestions(&readings, &logins);
        let recommended = suggestions
            .first()
            .and_then(|entry| data.account_of(entry))
            .and_then(|id| herd.iter().position(|member| member.id == id))
            .unwrap_or(0);
        Self {
            summary,
            alert: data.alert(&readings),
            herd,
            recommended,
            suggestions,
            accounts,
            actions,
            commands: Self::palette(&logins),
        }
    }
}
