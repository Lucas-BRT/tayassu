use crate::app::{App, Execute};
use crate::integrations::shell::{
    account_candidates, disabled_account_candidates, enabled_account_candidates,
};
use crate::ops::account::{edit, set_enabled};
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{AccountId, AccountLabel, Priority};

/// Edit an account's label or selection priority.
#[derive(Debug, Args)]
pub struct Edit {
    /// Account identifier.
    #[arg(add = ArgValueCandidates::new(account_candidates))]
    id: AccountId,
    /// New display label.
    #[arg(long, required_unless_present = "priority")]
    label: Option<AccountLabel>,
    /// New selection priority (lower values are preferred).
    #[arg(long)]
    priority: Option<Priority>,
}

impl Execute for Edit {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        edit(app, &self.id, self.label, self.priority, out)
    }
}

/// Include an account in automatic routing.
#[derive(Debug, Args)]
pub struct Enable {
    /// Account identifier.
    #[arg(add = ArgValueCandidates::new(disabled_account_candidates))]
    id: AccountId,
}

impl Execute for Enable {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        set_enabled(app, &self.id, true, out)
    }
}

/// Pause automatic routing to an account while keeping its profile.
#[derive(Debug, Args)]
pub struct Disable {
    /// Account identifier.
    #[arg(add = ArgValueCandidates::new(enabled_account_candidates))]
    id: AccountId,
}

impl Execute for Disable {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        set_enabled(app, &self.id, false, out)
    }
}
