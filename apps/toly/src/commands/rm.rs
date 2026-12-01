use crate::app::{App, Execute};
use crate::integrations::shell::account_candidates;
use crate::ops::account::remove;
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::AccountId;

/// Remove an account from `config.toml` (pass `--purge` to also delete profile data on disk).
///
/// Refused while the account has an active `toly run` session.
#[derive(Debug, Args)]
pub struct Rm {
    /// Account identifier to remove.
    #[arg(add = ArgValueCandidates::new(account_candidates))]
    id: AccountId,
    /// Also delete the isolated profile directory.
    #[arg(long)]
    purge: bool,
}

impl Execute for Rm {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        remove(app, &self.id, self.purge, out)
    }
}
