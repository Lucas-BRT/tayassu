//! What the home says about the accounts: armadillos, alert, suggestions and search.

use crate::agents::{AgentRoute, AgentTarget};
use crate::decision::Selection;
use crate::tui::QUOTA_LOW_PERCENT;
use crate::tui::quota::windows_left;
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::HashSet;
use toly_core::{
    AccountConfig, AccountHealth, AccountId, AccountStatus, ModelBucket, ProviderKind, StatusLookup,
};
use toly_mascot::{Coat, Posture};

/// Most suggestions listed under the prompt.
pub(super) const MAX_SUGGESTIONS: usize = 4;
/// For how long after being connected an account rolls in.
const JUST_CONNECTED: TimeDelta = TimeDelta::minutes(10);
/// Prefix that opens the command palette.
pub(super) const PALETTE_PREFIX: char = '/';

/// What choosing a line of the home does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Action {
    /// Leave the interface and run the agent.
    Run(AgentTarget),
    /// Run one account's agent on that account.
    RunOn(AccountId),
    /// Open the run options on one account.
    Options(AccountId),
    /// Leave the interface and sign the account in.
    Login(AccountId),
    Probe,
    /// Open the accounts screen, on one account when named.
    Accounts(Option<AccountId>),
    /// Put this text in the prompt.
    Search(String),
    /// Not in the interface yet: show the command that does it.
    Equivalent(String),
    /// Say why nothing can be done.
    Explain(String),
    Help,
    Quit,
}

/// One selectable line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    /// Heading the line is listed under in search results.
    pub(super) section: &'static str,
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) action: Action,
}

impl Entry {
    fn new(label: impl Into<String>, detail: impl Into<String>, action: Action) -> Self {
        Self {
            section: "ACTIONS",
            label: label.into(),
            detail: detail.into(),
            action,
        }
    }
}

fn login_entry(id: AccountId) -> Entry {
    Entry::new(format!("Log in to {id}"), "leaves toly", Action::Login(id))
}

/// The armadillo of one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Member {
    pub(super) id: AccountId,
    pub(super) provider: ProviderKind,
    pub(super) coat: Coat,
    pub(super) posture: Posture,
    /// The state in words, so that it does not depend on the drawing or on colour.
    pub(super) state: &'static str,
    /// Everything shown about the account while it is selected.
    pub(super) detail: String,
    /// The lines listed while it is selected and is not the recommended account.
    pub(super) actions: Vec<Entry>,
}

impl Member {
    /// The state, when the account needs attention.
    pub(super) fn alert(&self) -> Option<&'static str> {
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
    pub(super) summary: String,
    /// What the mascot says, one thing at a time.
    pub(super) alert: Option<String>,
    /// Enabled accounts from the first connected, which is the main armadillo.
    pub(super) herd: Vec<Member>,
    /// The armadillo of the account the first suggestion is about, else the main one.
    pub(super) recommended: usize,
    pub(super) suggestions: Vec<Entry>,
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

impl<'a> HomeData<'a> {
    fn readings(&self) -> Vec<Reading<'a>> {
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

    fn herd(&self, readings: &[Reading<'_>]) -> Vec<Member> {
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
                        Coat::companion(account.provider, usize::from(shade))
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
            Entry::new("Account details", "", Action::Accounts(Some(id.clone()))),
            Entry::new("Run options", "", Action::Options(id)),
            self.probe_entry(readings),
            Entry::new("Accounts", "", Action::Accounts(None)),
        ]
    }

    /// The account `entry` runs or logs in.
    fn account_of(&self, entry: &Entry) -> Option<AccountId> {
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

    fn run_entry(&self, route: &AgentRoute) -> Entry {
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

    fn probe_entry(&self, readings: &[Reading<'_>]) -> Entry {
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
    fn suggestions(&self, readings: &[Reading<'_>], logins: &[Entry]) -> Vec<Entry> {
        if readings.is_empty() {
            return vec![
                Entry::new(
                    "Import installed CLIs",
                    "",
                    Action::Equivalent("toly import".to_owned()),
                ),
                Entry::new(
                    "Add an account",
                    "",
                    Action::Equivalent("toly add <provider> <id>".to_owned()),
                ),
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

    /// The one thing the mascot says: a sign-in first, then a failed probe, quota running
    /// out and a newer release.
    fn alert(&self, readings: &[Reading<'_>]) -> Option<String> {
        if readings.is_empty() {
            return Some("No accounts yet. Let's find your CLIs.".to_owned());
        }
        let with = |health: AccountHealth| {
            readings
                .iter()
                .filter(move |reading| reading.health == health)
                .map(|reading| &reading.account.id)
        };
        if let Some(id) = with(AccountHealth::AuthRequired).next() {
            let others = with(AccountHealth::AuthRequired).count() - 1;
            return Some(if others == 0 {
                format!("{id} logged out. One sign-in fixes it.")
            } else {
                format!("{id} and {others} more logged out.")
            });
        }
        if let Some(id) = with(AccountHealth::ProbeError).next() {
            return Some(format!("{id}: the last probe failed."));
        }
        if !self.routes.is_empty() && self.routes.iter().all(|route| route.selection.is_err()) {
            return Some("No account is ready right now.".to_owned());
        }
        let low = self
            .routes
            .first()
            .and_then(|route| route.selection.as_ref().ok())
            .and_then(|selection| {
                let status = self.statuses.status_for(&selection.account.id)?;
                let left = status.lowest_remaining_percent(&selection.bucket, self.now)?;
                (left.value() < QUOTA_LOW_PERCENT)
                    .then(|| format!("{} is running out: {left} left.", selection.account.id))
            });
        low.or_else(|| {
            self.update
                .map(|version| format!("toly {version} is out. Run: toly update"))
        })
    }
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
                summary = format!("{summary}, {} needs login", logins.len());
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

    /// Every command of the palette. Those the interface does not have yet show the
    /// command line that does the same.
    fn palette(logins: &[Entry]) -> Vec<Entry> {
        let later = |command: &str| Action::Equivalent(command.to_owned());
        let login = if logins.is_empty() {
            later("toly login <id>")
        } else {
            Action::Search("log in ".to_owned())
        };
        [
            (
                "/run",
                "Route to the best account and run its CLI",
                Action::Search("run ".to_owned()),
            ),
            (
                "/accounts",
                "Quotas, cooldowns and sessions",
                Action::Accounts(None),
            ),
            (
                "/add",
                "Register an account and log in",
                later("toly add <provider> <id>"),
            ),
            (
                "/import",
                "Copy credentials from installed CLIs",
                later("toly import"),
            ),
            ("/login", "Authenticate an existing account", login),
            ("/probe", "Refresh quota windows", Action::Probe),
            (
                "/routing",
                "Project pins and policy",
                later("toly use <account>   or   toly where <provider>"),
            ),
            (
                "/doctor",
                "Check binaries, profiles and permissions",
                later("toly doctor"),
            ),
            ("/settings", "Preferences", later("toly config list")),
            (
                "/setup",
                "Background probe and shell integration",
                later("toly setup --help"),
            ),
            (
                "/update",
                "Update toly or provider CLIs",
                later("toly update   or   toly providers --help"),
            ),
            ("/help", "Keys of this screen", Action::Help),
            ("/quit", "Leave toly", Action::Quit),
            ("/uninstall", "Remove toly", later("toly uninstall")),
        ]
        .into_iter()
        .map(|(name, description, action)| Entry {
            section: "COMMANDS",
            label: name.to_owned(),
            detail: description.to_owned(),
            action,
        })
        .collect()
    }

    /// The lines matching `query`: commands after a `/`, otherwise accounts and actions.
    /// Lines containing the text come before those that only have its letters in order.
    pub(super) fn search(&self, query: &str) -> Vec<&Entry> {
        let query = query.to_lowercase();
        let pool: Vec<&Entry> = if query.starts_with(PALETTE_PREFIX) {
            self.commands.iter().collect()
        } else {
            self.accounts.iter().chain(&self.actions).collect()
        };
        let query = query.trim_end();
        let mut matches: Vec<(bool, &Entry)> = pool
            .into_iter()
            .filter_map(|entry| {
                let label = entry.label.to_lowercase();
                let contains = label.contains(query);
                (contains || Self::is_subsequence(query, &label)).then_some((!contains, entry))
            })
            .collect();
        // Stable, so each group keeps its listed order; sections stay together.
        matches.sort_by_key(|(loose, entry)| (entry.section != "ACCOUNTS", *loose));
        matches.into_iter().map(|(_, entry)| entry).collect()
    }

    fn is_subsequence(needle: &str, haystack: &str) -> bool {
        let mut letters = haystack.chars();
        needle
            .chars()
            .filter(|letter| !letter.is_whitespace())
            .all(|wanted| letters.any(|letter| letter == wanted))
    }
}
