//! One run started from the interface: what it reported, how it ended, and the choices
//! offered afterwards.

pub(super) mod flow;
#[cfg(test)]
mod tests;
pub(super) mod view;

use crate::run::decision::Selection;
use crate::run::observer::NoFailover;
use crate::run::spawn::AgentExit;
use chrono::{DateTime, Utc};
use crossterm::event::{KeyCode, KeyModifiers};
use std::time::Duration;
use toly_core::{AccountId, ProviderKind};

/// How long a failover waits for the user to stop it.
pub(super) const FAILOVER_DELAY: Duration = Duration::from_secs(3);

/// A rate limit one account of a run hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Limit {
    pub(super) account: AccountId,
    pub(super) resets_at: DateTime<Utc>,
}

/// What a run reported while it happened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SessionRecord {
    /// Each launch, in order.
    pub(super) launches: Vec<(AccountId, ProviderKind)>,
    pub(super) limits: Vec<Limit>,
    pub(super) no_failover: Option<NoFailover>,
    /// The user stopped a failover.
    pub(super) stopped: bool,
}

impl SessionRecord {
    pub(super) fn launched(&mut self, selection: &Selection) {
        self.launches
            .push((selection.account.id.clone(), selection.account.provider));
    }

    /// The account of the last agent that ran.
    pub(super) fn last_account(&self) -> Option<&AccountId> {
        self.launches.last().map(|(account, _)| account)
    }

    /// The limit that ended the last agent, if one did.
    fn closing_limit(&self) -> Option<&Limit> {
        let last = self.last_account()?;
        self.limits.iter().find(|limit| &limit.account == last)
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Completed,
    RateLimited,
    /// The agent ended with this status for a reason other than a limit.
    Failed(i32),
    /// Toly failed; carries why.
    Error(String),
}

/// A finished run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SessionEnd {
    /// What was asked for, as the user calls it.
    pub(super) asked: String,
    pub(super) record: SessionRecord,
    pub(super) result: Result<AgentExit, String>,
    pub(super) took: Duration,
}

impl SessionEnd {
    pub(super) fn outcome(&self) -> Outcome {
        match &self.result {
            Err(error) => Outcome::Error(error.clone()),
            Ok(exit) if *exit == AgentExit::SUCCESS => Outcome::Completed,
            Ok(_) if self.record.closing_limit().is_some() => Outcome::RateLimited,
            Ok(exit) => Outcome::Failed(exit.code()),
        }
    }

    /// The agent that ran last, or what was asked for when none did.
    pub(super) fn agent(&self) -> String {
        self.record
            .launches
            .last()
            .map_or_else(|| self.asked.clone(), |(_, provider)| provider.to_string())
    }

    pub(super) fn headline(&self) -> String {
        let agent = self.agent();
        match self.outcome() {
            Outcome::Completed => format!("{agent} exited normally"),
            Outcome::RateLimited => format!("{agent} stopped at a usage limit"),
            Outcome::Failed(code) => format!("{agent} exited with status {code}"),
            Outcome::Error(_) if self.record.launches.is_empty() => {
                format!("{agent} did not start")
            }
            Outcome::Error(_) => format!("{agent}: toly could not finish the run"),
        }
    }

    /// Why the run ended as it did, when the headline is not enough.
    pub(super) fn explanation(&self) -> Vec<String> {
        match self.outcome() {
            Outcome::Completed => Vec::new(),
            Outcome::Error(error) => vec![error],
            Outcome::Failed(_) => vec![
                "No usage limit was detected, so nothing was retried.".to_owned(),
                "What the agent printed is on the shell screen.".to_owned(),
            ],
            Outcome::RateLimited => {
                let why = if self.record.stopped {
                    "You stopped the failover."
                } else {
                    match &self.record.no_failover {
                        Some(NoFailover::ForcedAccount) => "A named account never fails over.",
                        Some(NoFailover::ResumedConversation) => {
                            "A resumed conversation stays on its account."
                        }
                        Some(NoFailover::TurnedOff) => "Failover was turned off for this run.",
                        Some(NoFailover::HandoverDeclined) => {
                            "The next CLI cannot take all the arguments, and that was not accepted."
                        }
                        Some(NoFailover::NoAttemptLeft) => "The next account hit a limit too.",
                        Some(NoFailover::NoAccount(_)) | None => {
                            "No other account could take over."
                        }
                    }
                };
                let mut lines = vec![why.to_owned(), "Nothing else was started.".to_owned()];
                if let Some(NoFailover::NoAccount(detail)) = &self.record.no_failover {
                    lines.push(detail.clone());
                }
                lines
            }
        }
    }
}

/// What the summary offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SummaryAction {
    Home,
    RunAgain,
    /// The accounts screen, on an account when one is worth a look.
    Accounts(Option<AccountId>),
}

/// The choices of the summary. Going home always comes first.
#[derive(Debug, Clone, Default)]
pub(super) struct SummaryState {
    selected: usize,
}

impl SummaryState {
    pub(super) fn actions(end: &SessionEnd) -> [(String, SummaryAction); 3] {
        let limited = end.record.limits.first();
        let accounts = match limited {
            Some(_) => "View cooldown",
            None => "View accounts",
        };
        let focus = limited
            .map(|limit| limit.account.clone())
            .or_else(|| end.record.last_account().cloned());
        [
            ("Back to home".to_owned(), SummaryAction::Home),
            (format!("Run {} again", end.asked), SummaryAction::RunAgain),
            (accounts.to_owned(), SummaryAction::Accounts(focus)),
        ]
    }

    /// Handles one key; an action ends the summary.
    pub(super) fn handle_key(&mut self, code: KeyCode, end: &SessionEnd) -> Option<SummaryAction> {
        let actions = Self::actions(end);
        let count = actions.len();
        match code {
            KeyCode::Down | KeyCode::Right | KeyCode::Char('j' | 'l') => {
                self.selected = (self.selected + 1) % count;
            }
            KeyCode::Up | KeyCode::Left | KeyCode::Char('k' | 'h') => {
                self.selected = (self.selected + count - 1) % count;
            }
            KeyCode::Esc => return Some(SummaryAction::Home),
            KeyCode::Enter => return actions.into_iter().nth(self.selected).map(|(_, a)| a),
            _ => {}
        }
        None
    }

    pub(super) const fn selected(&self) -> usize {
        self.selected
    }
}

/// Whether a key stops a failover. Only `esc` does, so that a stray `enter` cannot, and
/// `Ctrl-C`, after which no agent is ever launched.
pub(super) fn stops_failover(code: KeyCode, modifiers: KeyModifiers) -> bool {
    code == KeyCode::Esc
        || (code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL))
}

/// The whole seconds still to wait `elapsed` into a failover; `None` once it is over.
pub(super) fn seconds_left(elapsed: Duration) -> Option<u64> {
    FAILOVER_DELAY
        .checked_sub(elapsed)
        .filter(|left| !left.is_zero())
        .map(|left| left.as_secs() + u64::from(left.subsec_nanos() > 0))
}
