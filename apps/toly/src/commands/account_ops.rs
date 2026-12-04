use crate::app::{App, Execute};
use crate::integrations::shell::{
    account_candidates, disabled_account_candidates, enabled_account_candidates,
};
use crate::ops::account::{edit, set_enabled};
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{AccountId, AccountLabel, Priority, ShareBetweenAccounts};

/// Edit an account's label or selection priority.
#[derive(Debug, Args)]
pub struct Edit {
    /// Account identifier.
    #[arg(add = ArgValueCandidates::new(account_candidates))]
    id: AccountId,
    /// New display label.
    #[arg(long, required_unless_present_any = ["priority", "share_between_accounts"])]
    label: Option<AccountLabel>,
    /// New selection priority (lower values are preferred).
    #[arg(long)]
    priority: Option<Priority>,
    /// Control which non-auth host configs are shared across accounts (`all`, `none`, or
    /// comma-separated: `mcp`, `permissions`, `trust`, `plugins`).
    #[arg(long, value_name = "SPEC")]
    share_between_accounts: Option<ShareBetweenAccounts>,
}

impl Execute for Edit {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        edit(
            app,
            &self.id,
            self.label,
            self.priority,
            self.share_between_accounts,
            out,
        )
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
