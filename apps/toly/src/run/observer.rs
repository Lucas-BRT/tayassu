//! What a run reports while it happens, and the say its host has before it changes account.

use crate::run::decision::Selection;
use crate::run::handover::HandoverQuestion;
use crate::run::paid_usage::PaidQuestion;
use anyhow::Result;
use toly_core::{AccountId, CooldownEntry};

/// Why a rate-limited run did not move to another account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoFailover {
    /// The account was named explicitly.
    ForcedAccount,
    /// The conversation being resumed belongs to the account.
    ResumedConversation,
    /// The request turned failover off.
    TurnedOff,
    /// The next CLI could not be given all that was asked, and that was not accepted.
    HandoverDeclined,
    /// The run already used every attempt it has.
    NoAttemptLeft,
    /// No other account could take over; carries the routing error.
    NoAccount(String),
}

/// Follows a run. The defaults suit the command line: nothing is kept and every failover
/// happens at once.
pub(crate) trait RunObserver {
    /// The agent is about to be launched.
    fn launching(&mut self, _selection: &Selection) {}

    /// The agent stopped at a rate limit and the cooldown is saved.
    fn rate_limited(&mut self, _account: &AccountId, _cooldown: &CooldownEntry) {}

    /// Whether to go on to `next` after a rate limit. Nothing of it is touched before.
    ///
    /// # Errors
    ///
    /// Returns an error if the answer cannot be asked for; the run then fails.
    fn confirm_failover(&mut self, _next: &Selection) -> Result<bool> {
        Ok(true)
    }

    /// Whether to run an account that would go on at the user's cost. Nothing of it is
    /// touched before.
    ///
    /// # Errors
    ///
    /// Returns an error if the answer cannot be asked for; the run then fails.
    fn confirm_paid_usage(&mut self, question: &PaidQuestion) -> Result<bool> {
        question.ask()
    }

    /// Whether to go on to an account whose CLI cannot be given all that was asked.
    /// It replaces [`Self::confirm_failover`] for that move, and nothing of the account
    /// is touched before.
    ///
    /// # Errors
    ///
    /// Returns an error if the answer cannot be asked for; the run then fails.
    fn confirm_handover(&mut self, question: &HandoverQuestion) -> Result<bool> {
        question.ask()
    }

    /// A rate limit will not be followed by another attempt.
    fn no_failover(&mut self, _reason: NoFailover) {}
}

/// A run nobody follows.
pub(crate) struct Unattended;

impl RunObserver for Unattended {}
