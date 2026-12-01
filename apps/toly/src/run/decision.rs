//! Which account routing chose and why the others were passed over, as data.

use crate::run::handover::Carried;
use crate::run::routing::RunRequest;
use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use toly_core::{
    AccountConfig, AccountId, ChainName, FallbackTarget, ModelBucket, SelectionPolicy,
    Unavailability,
};

/// Why the selected account was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionReason {
    Forced,
    Chain,
    Resume,
    ProjectPreference,
    Policy,
    /// No account had included quota left; the user is asked before this one runs.
    PaidUsage,
}

impl fmt::Display for SelectionReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Forced => "explicit account",
            Self::Chain => "first available fallback target, ranked by policy",
            Self::Resume => "previous account for this conversation",
            Self::ProjectPreference => "preferred account from .toly.toml",
            Self::Policy => "highest-ranked available account",
            Self::PaidUsage => "paid usage, no account having included quota left",
        })
    }
}

/// The account, bucket and reason of one routing choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) account: AccountConfig,
    pub(crate) bucket: ModelBucket,
    pub(crate) reason: SelectionReason,
}

/// Why an account was not chosen for a target it matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SkipCause {
    Unavailable(Unavailability),
    /// Eligible, but selection precedence or the policy favored the chosen account.
    Outranked,
}

impl fmt::Display for SkipCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(unavailability) => unavailability.fmt(formatter),
            Self::Outranked => formatter
                .write_str("eligible; selection precedence or policy favored the chosen account"),
        }
    }
}

/// An account that was not chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SkippedAccount {
    account: AccountId,
    /// The routing target it matched and why it lost it; `None` when it matches no target.
    target: Option<(FallbackTarget, SkipCause)>,
}

impl SkippedAccount {
    pub(crate) const fn outside_targets(account: AccountId) -> Self {
        Self {
            account,
            target: None,
        }
    }

    pub(crate) const fn for_target(
        account: AccountId,
        target: FallbackTarget,
        cause: SkipCause,
    ) -> Self {
        Self {
            account,
            target: Some((target, cause)),
        }
    }
}

impl fmt::Display for SkippedAccount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.target {
            Some((target, cause)) => write!(formatter, "{} ({target}): {cause}", self.account),
            None => write!(formatter, "{}: outside routing targets", self.account),
        }
    }
}

/// A routing choice together with everything that explains it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoutingDecision {
    pub(crate) selection: Selection,
    pub(crate) policy: SelectionPolicy,
    /// The fallback chain used, when it is what made the choice.
    pub(crate) chain: Option<ChainName>,
    /// The project's preferred account for the selected provider, chosen or not.
    pub(crate) project_preference: Option<AccountId>,
    /// Every other configured account, in configuration order, once per matching target.
    pub(crate) skipped: Vec<SkippedAccount>,
}

/// What a run would launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunPlan {
    pub(crate) decision: RoutingDecision,
    pub(crate) executable: PathBuf,
    /// Variables that put the agent in the account's profile.
    pub(crate) environment: Vec<(String, String)>,
    /// What the agent would be given.
    pub(crate) arguments: Vec<String>,
    /// Whether the user would be asked before the account runs on paid usage.
    pub(crate) asks_for_paid_usage: bool,
    /// How [`Self::arguments`] were rewritten, when the account's CLI is not the one
    /// they were written for.
    pub(crate) start: Option<Carried>,
    /// What a failover to each other provider of the targets would launch.
    pub(crate) handovers: Vec<Carried>,
}

impl RunPlan {
    /// Writes what `--dry-run` and `where` print for `req`.
    pub(crate) fn write_to(&self, out: &mut impl Write, req: &RunRequest) -> io::Result<()> {
        // Nothing was fetched: say so when the request would have fetched quota.
        let quota_note = req
            .require_quota
            .then_some("last recorded measurement (dry-run)");
        self.decision.write_to(out, quota_note)?;
        let Selection {
            account, bucket, ..
        } = &self.decision.selection;
        writeln!(out, "target: {}:{bucket}", account.provider)?;
        if self.asks_for_paid_usage {
            writeln!(
                out,
                "paid usage: the plan limit is used up; toly asks before launching"
            )?;
        }
        writeln!(out, "executable: {}", self.executable.display())?;
        for (key, value) in &self.environment {
            writeln!(out, "env: {key}={value}")?;
        }
        if !self.arguments.is_empty() {
            writeln!(out, "args: {:?}", self.arguments)?;
        }
        if let Some(carried) = &self.start {
            writeln!(
                out,
                "args rewritten from {}: {}",
                carried.from,
                carried.command()
            )?;
            for loss in carried.losses() {
                writeln!(out, "  asks first, not carried over: {loss}")?;
            }
        }
        for carried in &self.handovers {
            writeln!(out, "failover to {}: {}", carried.to, carried.command())?;
            for loss in carried.losses() {
                writeln!(out, "  asks first, not carried over: {loss}")?;
            }
        }
        Ok(())
    }
}

impl RoutingDecision {
    /// Writes the explanation printed by `--dry-run` and `where`.
    pub(crate) fn write_to(
        &self,
        out: &mut impl Write,
        quota_note: Option<&str>,
    ) -> io::Result<()> {
        let Selection {
            account, reason, ..
        } = &self.selection;
        writeln!(out, "account: {}", account.id)?;
        if let Some(note) = quota_note {
            writeln!(out, "quota: {note}")?;
        }
        writeln!(out, "policy: {}", self.policy)?;
        writeln!(out, "selection: {reason}")?;
        if let Some(chain) = &self.chain {
            writeln!(out, "chain: {chain}")?;
        }
        if let Some(preferred) = &self.project_preference {
            writeln!(
                out,
                "project preference for {}: {preferred}",
                account.provider
            )?;
        }
        for skipped in &self.skipped {
            writeln!(out, "skipped {skipped}")?;
        }
        Ok(())
    }
}
