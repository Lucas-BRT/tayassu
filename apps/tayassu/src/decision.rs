//! Which account routing chose and why the others were passed over, as data.

use std::fmt;
use std::io::{self, Write};
use tayassu_core::{
    AccountConfig, AccountId, FallbackTarget, ModelBucket, SelectionPolicy, Unavailability,
};

/// Why the selected account was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionReason {
    Forced,
    Chain,
    Resume,
    ProjectPreference,
    Policy,
}

impl fmt::Display for SelectionReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Forced => "explicit account",
            Self::Chain => "first available fallback target, ranked by policy",
            Self::Resume => "previous account for this conversation",
            Self::ProjectPreference => "preferred account from .tayassu.toml",
            Self::Policy => "highest-ranked available account",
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
    pub(crate) chain: Option<String>,
    /// The project's preferred account for the selected provider, chosen or not.
    pub(crate) project_preference: Option<AccountId>,
    /// Every other configured account, in configuration order, once per matching target.
    pub(crate) skipped: Vec<SkippedAccount>,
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
