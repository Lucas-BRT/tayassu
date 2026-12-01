use crate::app::{App, Execute};
use crate::shell::{account_candidates, disabled_account_candidates, enabled_account_candidates};
use anyhow::{Context, Result};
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

/// Changes the values given for `id` and saves the configuration.
pub(crate) fn edit(
    app: &mut App,
    id: &AccountId,
    label: Option<AccountLabel>,
    priority: Option<Priority>,
    out: &mut dyn Write,
) -> Result<()> {
    app.with_current_config(|locked| {
        let account = locked
            .config
            .find_account_mut(id)
            .with_context(|| format!("account '{id}' not found"))?;
        if let Some(label) = label {
            account.label = label;
        }
        if let Some(priority) = priority {
            account.priority = priority;
        }
        locked.save_config()?;
        writeln!(out, "Updated account '{id}'")?;
        Ok(())
    })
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

pub(crate) fn set_enabled(
    app: &mut App,
    id: &AccountId,
    enabled: bool,
    out: &mut dyn Write,
) -> Result<()> {
    app.with_current_config(|locked| {
        locked
            .config
            .find_account_mut(id)
            .with_context(|| format!("account '{id}' not found"))?
            .enabled = enabled;
        locked.save_config()?;
        let verb = if enabled { "Enabled" } else { "Disabled" };
        writeln!(out, "{verb} account '{id}'")?;
        Ok(())
    })
}
